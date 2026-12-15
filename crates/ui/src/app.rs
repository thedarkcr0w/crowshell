//! What a small app's window is made of (the accessories: Notepad, Calculator, Paint, Games):
//! its own title bar, Aero-glass, drawing that notes where things are, the mouse and the
//! keyboard as plain events, menus, worker threads, and a picture of it all without a window.
//!
//! An app is an [`App`]: it draws itself with a [`Ui`] and answers [`Ev`]ents. Drawing is also
//! what decides where things are: [`Ui::hit`] notes a place and what it is, and the host looks
//! points up in the notes of the last frame. [`run`] opens the window, [`snapshot`] draws it
//! into a PNG.

pub mod field;

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crow_render::{Align, Backend, Canvas, Color, Frame, Rect, Renderer, Surface, TextStyle};
use crow_theme::window::{BASE_OPAQUE, BORDER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_win32::cursor::{self, Cursor};
use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi};

use crate::caption::Caption;
use crate::{glass, menu, place};

/// Posted to the window when a worker has something for the app ([`Cx::work`]).
pub const READY: u32 = WM_APP + 60;

/// What a place in the window is: the app's own kinds of things, and which one of a kind.
pub type Id = (u16, usize);

/// Behind a question: swallows the clicks that are not for it.
pub const SCRIM: Id = (u16::MAX, 0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Something that happened. Places are DIPs in the window.
#[derive(Debug)]
pub enum Ev {
    /// The window was made.
    Start,
    /// A button was pressed; `clicks` counts presses in quick succession. The mouse is the
    /// window's until it is let go.
    Down {
        x: f32,
        y: f32,
        id: Option<Id>,
        button: Button,
        clicks: u32,
    },
    Move {
        x: f32,
        y: f32,
    },
    Up {
        x: f32,
        y: f32,
        button: Button,
    },
    /// The left button was let go over the same thing it was pressed on, when `Down` was not
    /// wanted.
    Click(Id),
    /// The mouse left the window, or something else took it away in the middle of a drag.
    Leave,
    Wheel {
        x: f32,
        y: f32,
        notches: f32,
        across: bool,
    },
    Key(u16),
    KeyUp(u16),
    Char(char),
    Timer(usize),
    /// An entry of the menu was chosen ([`Cx::menu`]).
    Picked(usize),
    Focus(bool),
    Dropped(Vec<PathBuf>),
    /// A worker is done.
    Ready,
    /// It was minimized: nothing needs to be at hand for drawing.
    Hidden,
    /// A message of the app's own, or `WM_MOVE`: the window is somewhere else; or
    /// `WM_TIMECHANGE` and `WM_POWERBROADCAST`: the PC's clock was set, or it was asleep.
    Posted(Msg),
    /// The window is asked to close; wanted means it stays.
    Close,
    /// It is going away, or Windows is.
    End,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    fn now() -> Self {
        let (ctrl, alt) = (key_down(VK_CONTROL), key_down(VK_MENU));
        Self {
            // Not both: together they are AltGr, which types.
            ctrl: ctrl && !alt,
            shift: key_down(VK_SHIFT),
            alt: alt && !ctrl,
        }
    }
}

pub trait App: 'static {
    fn draw(&mut self, ui: &mut Ui<'_, '_>);
    /// Whether it was wanted: then the window is drawn again (and, for keys, Windows does
    /// nothing with them).
    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool;
    /// Whether the window is, the next time, where it is now and as large.
    fn keeps_place(&self) -> bool {
        true
    }
    /// Whether Tab goes through what can be clicked, and Enter and Space click it then, where
    /// the app has no use of its own for Tab.
    fn tabs(&self) -> bool {
        false
    }
    /// Whether Tab stops at `id`, where it [goes through](App::tabs) what can be clicked:
    /// not at what is drawn on with the mouse or dragged (a picture, a slider), whose
    /// click would do what the user did not ask for.
    fn stops(&self, _id: Id) -> bool {
        true
    }
    /// The pointer over what is at a place.
    fn cursor(&self, _x: f32, _y: f32, _over: Option<Id>) -> Cursor {
        Cursor::Arrow
    }
    /// Where the menu key (and Shift+F10) right-clicks, when the app has no use of its own
    /// for it: what is selected, if it is seen. Where Tab is, comes first.
    fn menu_at(&self) -> Option<(f32, f32)> {
        None
    }
    /// Whether the window has no title bar now (a film in full screen): no buttons are drawn
    /// in its corner, and it is dragged by nothing.
    fn bare(&self) -> bool {
        false
    }
}

/// What an app has to work with when something happens.
pub struct Cx<'a> {
    /// None while a picture is made, without a window.
    pub win: Option<Win>,
    pub r: &'a Renderer,
    pub st: &'a Styles,
    pub size: (f32, f32),
    pub mods: Mods,
    /// Where the mouse was last, and over what.
    pub at: (f32, f32),
    pub hover: Option<Id>,
    menu: Option<(Vec<menu::Entry>, (f32, f32))>,
}

impl Cx<'_> {
    pub fn redraw(&self) {
        if let Some(w) = self.win {
            w.invalidate();
        }
    }

    pub fn timer(&self, id: usize, ms: u32) {
        if let Some(w) = self.win {
            w.set_timer(id, ms);
        }
    }

    pub fn stop(&self, id: usize) {
        if let Some(w) = self.win {
            w.kill_timer(id);
        }
    }

    pub fn close(&self) {
        if let Some(w) = self.win {
            w.close();
        }
    }

    pub fn title(&self, title: &str) {
        if let Some(w) = self.win {
            w.set_title(title);
        }
    }

    pub fn copy(&self, text: &str) -> bool {
        self.win
            .is_some_and(|w| crow_win32::clipboard::set_text(w, text).is_ok())
    }

    /// Opens a menu with its top left at a place.
    pub fn menu(&mut self, entries: Vec<menu::Entry>, at: (f32, f32)) {
        self.menu = Some((entries, at));
    }

    /// Does `f` on a thread of its own (with a COM apartment), sends on what it returns and
    /// says [`Ev::Ready`]. Without a window it is done right away.
    pub fn work<T: Send + 'static>(
        &self,
        tx: &Sender<T>,
        f: impl FnOnce() -> Option<T> + Send + 'static,
    ) {
        let tx = tx.clone();
        let Some(win) = self.win else {
            if let Some(t) = f() {
                let _ = tx.send(t);
            }
            return;
        };
        let spawned = std::thread::Builder::new().spawn(move || {
            let _com = crow_win32::com::init_sta();
            if let Some(t) = f()
                && tx.send(t).is_ok()
            {
                win.post(READY, 0, 0);
            }
        });
        if let Err(e) = spawned {
            eprintln!("worker not started: {e}");
        }
    }
}

// --- Drawing --------------------------------------------------------------------------------

/// The text styles apps have in common. `_c` is centered, `_r` ends at the right.
pub struct Styles {
    pub title: TextStyle,
    pub heading: TextStyle,
    pub strong: TextStyle,
    pub strong_c: TextStyle,
    pub body: TextStyle,
    pub body_c: TextStyle,
    pub body_r: TextStyle,
    pub small: TextStyle,
    pub small_c: TextStyle,
    pub small_r: TextStyle,
    pub wrap: TextStyle,
    pub glyph: TextStyle,
    pub glyph_small: TextStyle,
    pub glyph_big: TextStyle,
}

impl Styles {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            title: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
            heading: r.text_style(FONT, 15.0, S, Align::Leading)?,
            strong: r.text_style(FONT, 12.5, S, Align::Leading)?,
            strong_c: r.text_style(FONT, 12.5, S, Align::Center)?,
            body: r.text_style(FONT, 12.5, N, Align::Leading)?,
            body_c: r.text_style(FONT, 12.5, N, Align::Center)?,
            body_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
            small: r.text_style(FONT, 11.5, N, Align::Leading)?,
            small_c: r.text_style(FONT, 11.5, N, Align::Center)?,
            small_r: r.text_style(FONT, 11.5, N, Align::Trailing)?,
            wrap: r
                .text_style(FONT, 12.5, N, Align::Leading)?
                .untrimmed()?
                .wrapped()?,
            glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            glyph_big: r.text_style(FONT_ICONS, 28.0, N, Align::Center)?,
        })
    }
}

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Normal,
    Primary,
    Danger,
    /// A choice, and whether it is on.
    Toggle(bool),
    /// Nothing behind it until the mouse is over it, and whether it is on.
    Flat(bool),
    /// Cannot be clicked now.
    Off,
}

/// The question over the window ([`Ui::ask`]), as it was drawn last: what can be chosen, and
/// which of it has the keyboard.
#[derive(Default)]
struct Asked {
    choices: Vec<(Id, String, Kind)>,
    on: Option<usize>,
}

impl Asked {
    /// On to the next choice, from the one Enter would take.
    fn step(&mut self, back: bool) {
        let n = self.choices.len();
        let usual = self.choices.iter().position(|c| c.2 == Kind::Primary);
        let from = self.on.or(usual).unwrap_or(n - 1);
        self.on = Some((from + if back { n - 1 } else { 1 }) % n);
    }

    /// The one that begins with a letter; N is also what "Don't save" goes by. Not one that
    /// is there to be careful with.
    fn letter(&self, c: char) -> Option<Id> {
        let fits = |label: &str| {
            let l = label.to_lowercase();
            match l.starts_with("don't") {
                true => c == 'N',
                false => l.starts_with(c.to_ascii_lowercase()),
            }
        };
        let mut all = self.choices.iter().filter(|c| fits(&c.1));
        let (one, more) = (all.next()?, all.next());
        (more.is_none() && one.2 != Kind::Danger).then_some(one.0)
    }
}

/// One frame of an app.
pub struct Ui<'a, 'c> {
    pub c: &'a mut Canvas<'c>,
    pub r: &'a Renderer,
    pub st: &'a Styles,
    pub hover: Option<Id>,
    /// What the left button is down on.
    pub down: Option<Id>,
    /// The window does not let anything through.
    pub opaque: bool,
    hits: &'a mut Vec<(Rect, Id)>,
    asked: &'a mut Asked,
    clip: Option<Rect>,
}

pub fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(
        x,
        y,
        (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0),
    )
}

impl<'c> Ui<'_, 'c> {
    pub fn size(&self) -> (f32, f32) {
        self.c.size()
    }

    /// Notes that `id` is at `r`; what is noted later lies on top.
    pub fn hit(&mut self, r: Rect, id: Id) {
        let r = self.clip.map_or(r, |c| intersect(c, r));
        if r.w > 0.0 && r.h > 0.0 {
            self.hits.push((r, id));
        }
    }

    pub fn hot(&self, id: Id) -> bool {
        self.hover == Some(id)
    }

    pub fn held(&self, id: Id) -> bool {
        self.down == Some(id) && self.hot(id)
    }

    /// Draws with everything clipped to `r`.
    pub fn clip(&mut self, r: Rect, f: impl FnOnce(&mut Ui<'_, 'c>)) {
        let inner = self.clip.map_or(r, |c| intersect(c, r));
        let Ui {
            c,
            r: rend,
            st,
            hover,
            down,
            opaque,
            hits,
            asked,
            ..
        } = self;
        c.clip(r, |c| {
            f(&mut Ui {
                c,
                r: rend,
                st,
                hover: *hover,
                down: *down,
                opaque: *opaque,
                hits,
                asked,
                clip: Some(inner),
            })
        });
    }

    pub fn text(&mut self, s: &str, style: &TextStyle, r: Rect, color: Color) {
        self.c.text(&utf16(s), style, r, color);
    }

    pub fn glyph(&mut self, g: char, style: &TextStyle, r: Rect, color: Color) {
        let mut b = [0u16; 2];
        self.c.text(g.encode_utf16(&mut b), style, r, color);
    }

    pub fn width(&self, s: &str, style: &TextStyle) -> f32 {
        self.r.measure(&utf16(s), style)
    }

    /// The plate of something that can be clicked; returns the color of what is on it.
    pub fn plate(&mut self, r: Rect, radius: f32, id: Id, kind: Kind) -> Color {
        let hot = self.hot(id) && kind != Kind::Off;
        let held = self.held(id);
        let white = |a| Color::rgba(255, 255, 255, a);
        let bg = match kind {
            Kind::Primary | Kind::Toggle(true) => ACCENT.with_alpha(match (held, hot) {
                (true, _) => 0.65,
                (_, true) => 1.0,
                _ => 0.8,
            }),
            Kind::Danger => RED.with_alpha(if held {
                0.6
            } else if hot {
                0.95
            } else {
                0.75
            }),
            Kind::Normal | Kind::Toggle(false) => white(match (held, hot) {
                (true, _) => 0.05,
                (_, true) => 0.14,
                _ => 0.08,
            }),
            Kind::Flat(on) => white(match (held, hot, on) {
                (true, ..) => 0.06,
                (_, true, true) => 0.16,
                (_, true, false) => 0.09,
                (_, _, true) => 0.12,
                _ => 0.0,
            }),
            Kind::Off => white(0.03),
        };
        if bg.a > 0.0 {
            self.c.fill_round_rect(r, radius, bg);
        }
        if kind == Kind::Off {
            return FAINT;
        }
        self.hit(r, id);
        TEXT
    }

    pub fn button(&mut self, r: Rect, label: &str, id: Id, kind: Kind) {
        let color = self.plate(r, 8.0, id, kind);
        let st = self.st;
        self.text(label, &st.strong_c, r, color);
    }

    /// A button with a picture from the icon font.
    pub fn icon(&mut self, r: Rect, glyph: char, id: Id, kind: Kind) {
        let color = self.plate(r, 8.0, id, kind);
        let st = self.st;
        self.glyph(glyph, &st.glyph, r, color);
    }

    /// How wide a button is.
    pub fn button_w(&self, label: &str) -> f32 {
        (self.width(label, &self.st.strong_c) + 28.0).ceil()
    }

    /// The bar along something that scrolls up and down: `area` is where it is seen,
    /// `position` and `shown` are parts of 1 of the whole. Returns the thumb.
    pub fn scrollbar(&mut self, area: Rect, position: f32, shown: f32, id: Id) -> Rect {
        let track = Rect::new(area.right() - 12.0, area.y, 12.0, area.h);
        if shown >= 1.0 {
            return Rect::new(track.x, track.y, 0.0, 0.0);
        }
        let h = (area.h * shown).max(32.0).min(area.h);
        let y = area.y + (area.h - h) * position.clamp(0.0, 1.0);
        let wide = self.hot(id) || self.down == Some(id);
        let w = if wide { 8.0 } else { 4.0 };
        let thumb = Rect::new(track.right() - 2.0 - w, y + 2.0, w, h - 4.0);
        let a = if wide { 0.38 } else { 0.24 };
        self.c
            .fill_round_rect(thumb, w / 2.0, Color::rgba(255, 255, 255, a));
        self.hit(track, id);
        Rect::new(track.x, y, track.w, h)
    }

    /// A question over the whole window; the choices stand at its right, the last one
    /// outermost.
    pub fn ask(&mut self, title: &str, body: &str, choices: &[(&str, Id, Kind)]) {
        let (w, h) = self.size();
        self.c
            .fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(0, 0, 0, 0.45));
        self.hit(Rect::new(0.0, 0.0, w, h), SCRIM);
        let st = self.st;
        let cw = 440.0f32.min(w - 32.0);
        let bh = self.r.measure_height(&utf16(body), &st.wrap, cw - 48.0);
        let ch = 24.0 + 26.0 + bh + 24.0 + 34.0 + 20.0;
        let r = Rect::new((w - cw) / 2.0, ((h - ch) * 0.42).max(8.0), cw, ch);
        self.c
            .shadow(r, 14.0, 10.0, 32.0, Color::rgba(0, 0, 0, 0.5));
        self.c
            .fill_round_rect(r, 14.0, Color::rgba(38, 38, 44, 1.0));
        self.c
            .stroke_round_rect(r.inset(0.5, 0.5), 13.5, BORDER, 1.0);
        let x = r.x + 24.0;
        let t = Rect::new(x, r.y + 18.0, cw - 48.0, 28.0);
        self.text(title, &st.heading, t, TEXT);
        let b = Rect::new(x, r.y + 52.0, cw - 48.0, bh + 4.0);
        self.text(body, &st.wrap, b, MUTED);
        let mut right = r.right() - 20.0;
        for (i, (label, id, kind)) in choices.iter().enumerate().rev() {
            let bw = self.button_w(label).max(84.0);
            let at = Rect::new(right - bw, r.bottom() - 54.0, bw, 34.0);
            self.button(at, label, *id, *kind);
            if self.asked.on == Some(i) {
                let ring = at.inset(-2.0, -2.0);
                self.c
                    .stroke_round_rect(ring, 10.0, TEXT.with_alpha(0.9), 1.5);
            }
            right -= bw + 8.0;
        }
        self.asked.choices = choices
            .iter()
            .map(|(label, id, kind)| (*id, label.to_string(), *kind))
            .collect();
    }
}

// --- The window -----------------------------------------------------------------------------

pub struct Options {
    /// The window class, such as "CrowShell.Notepad".
    pub class: &'static str,
    pub title: String,
    pub size: (f32, f32),
    pub min: (f32, f32),
    /// Height of the title bar, which the window is dragged by where nothing is.
    pub caption: f32,
    pub backend: Backend,
}

struct Host<A: App> {
    app: A,
    r: Renderer,
    st: Styles,
    surface: Option<Surface>,
    caption: Caption,
    backend: Backend,
    /// It never takes the focus.
    aside: bool,
    /// What its place is kept as ([`place`]).
    class: &'static str,
    min: (f32, f32),
    menu_class: String,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    hits: Vec<(Rect, Id)>,
    asked: Asked,
    hover: Option<Id>,
    press: Option<Id>,
    /// What the keyboard is on ([`App::tabs`]).
    keyed: Option<Id>,
    /// The key that is down did something here: it types nothing.
    eaten: bool,
    captured: bool,
    tracking: bool,
    opaque: bool,
    at: (f32, f32),
    /// When, where and how many times the button was last pressed.
    clicks: (Option<Instant>, (f32, f32), u32),
    /// The first half of a character that comes in two.
    half: crow_win32::msg::Halves,
    /// The last key was one with Alt that the app wanted.
    with_alt: bool,
    /// The same with Ctrl.
    with_ctrl: bool,
    /// The last key answered a question: it types nothing.
    answered: bool,
}

/// How fast two clicks have to be, as it is set in Windows.
fn twice_within() -> Duration {
    Duration::from_millis(crow_win32::inputprefs::double_click_ms().into())
}

fn client_size(win: Win) -> (f32, f32) {
    let (w, h) = win.client_size_px();
    let d = win.dpi();
    (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
}

/// Draws a frame and notes where things are.
#[allow(clippy::too_many_arguments)]
fn frame<A: App>(
    app: &mut A,
    c: &mut Canvas<'_>,
    r: &Renderer,
    st: &Styles,
    hits: &mut Vec<(Rect, Id)>,
    asked: &mut Asked,
    hover: Option<Id>,
    down: Option<Id>,
    opaque: bool,
) {
    let (w, h) = c.size();
    c.clear(Color::TRANSPARENT);
    let base = if opaque {
        BASE_OPAQUE
    } else {
        crow_theme::window::base()
    };
    c.fill_rect(Rect::new(0.0, 0.0, w, h), base);
    glass::sheen(c);
    hits.clear();
    asked.choices.clear();
    app.draw(&mut Ui {
        c,
        r,
        st,
        hover,
        down,
        opaque,
        hits,
        asked,
        clip: None,
    });
    if asked.choices.is_empty() {
        asked.on = None;
    }
}

/// Where something can be clicked: nothing lies on it there.
fn click_at(hits: &[(Rect, Id)], (r, id): (Rect, Id)) -> Option<(f32, f32)> {
    let y = r.y + r.h / 2.0;
    [r.x + r.w / 2.0, r.x + 10.0, r.right() - 10.0]
        .into_iter()
        .map(|x| (x, y))
        .find(|(x, y)| find(hits, *x, *y) == Some(id))
}

/// What the keyboard goes to after `now` (or before it): the next thing that can be clicked,
/// where a question is asked only of its answers. (Pure; unit tested.)
fn next_stop(
    hits: &[(Rect, Id)],
    now: Option<Id>,
    back: bool,
    wanted: impl Fn(Id) -> bool,
) -> Option<Id> {
    let asked = hits.iter().rposition(|h| h.1 == SCRIM).map_or(0, |i| i + 1);
    let mut stops: Vec<Id> = Vec::new();
    for (r, id) in &hits[asked..] {
        // Not what scrolls.
        let thin = r.w.min(r.h) <= 12.0;
        let new = !stops.contains(id) && (asked > 0 || wanted(*id));
        if !thin && new && click_at(hits, (*r, *id)).is_some() {
            stops.push(*id);
        }
    }
    let n = stops.len();
    let i = match now.and_then(|id| stops.iter().position(|s| *s == id)) {
        Some(i) if back => (i + n - 1) % n,
        Some(i) => (i + 1) % n,
        None if back => n.checked_sub(1)?,
        None => 0,
    };
    stops.get(i).copied()
}

fn find(hits: &[(Rect, Id)], x: f32, y: f32) -> Option<Id> {
    hits.iter()
        .rev()
        .find(|(r, _)| r.contains(x, y))
        .map(|(_, id)| *id)
}

impl<A: App> Host<A> {
    fn new(o: &Options, r: Renderer, app: A, aside: bool) -> crow_win32::Result<Self> {
        Ok(Host {
            app,
            st: Styles::new(&r)?,
            surface: None,
            caption: Caption::new(&r, o.caption)?,
            r,
            backend: o.backend,
            aside,
            class: o.class,
            min: o.min,
            menu_class: format!("{}.Menu", o.class),
            menu: None,
            hits: Vec::new(),
            asked: Asked::default(),
            hover: None,
            press: None,
            keyed: None,
            eaten: false,
            captured: false,
            tracking: false,
            opaque: false,
            at: (0.0, 0.0),
            clicks: (None, (0.0, 0.0), 0),
            half: Default::default(),
            with_alt: false,
            with_ctrl: false,
            answered: false,
        })
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// Tells the app, draws again if it wanted to know, opens the menu it asked for.
    fn tell(&mut self, win: Win, ev: Ev) -> bool {
        let mut cx = Cx {
            win: Some(win),
            r: &self.r,
            st: &self.st,
            size: client_size(win),
            mods: Mods::now(),
            at: self.at,
            hover: self.hover,
            menu: None,
        };
        let wanted = self.app.on(ev, &mut cx);
        let asked = cx.menu;
        if let Some((entries, at)) = asked {
            self.open_menu(win, entries, at);
        }
        if wanted {
            win.invalidate();
        }
        wanted
    }

    /// Tab, and what clicks what it is on. Whether the key was one of these.
    fn stop_key(&mut self, win: Win, m: &Msg) -> bool {
        if !self.app.tabs() || key_down(VK_CONTROL) || key_down(VK_MENU) {
            return false;
        }
        let k = m.vkey();
        if k == VK_TAB.0 {
            let app = &self.app;
            let back = key_down(VK_SHIFT);
            self.keyed = next_stop(&self.hits, self.keyed, back, |id| app.stops(id));
            win.invalidate();
            return true;
        }
        // Return and Space.
        if k != 0x0D && k != 0x20 {
            return false;
        }
        let here = |h: &&(Rect, Id)| Some(h.1) == self.keyed;
        let Some(hit) = self.hits.iter().rev().find(here).copied() else {
            return false;
        };
        if !m.repeated()
            && let Some(at) = click_at(&self.hits, hit)
        {
            let keyed = self.keyed;
            self.down(win, at, Button::Left);
            // A line of text takes the press itself: then the keys are its own.
            let pressed = self.press.is_some();
            self.up(win, at, Button::Left);
            (self.hover, self.keyed) = (None, keyed.filter(|_| pressed));
        }
        true
    }

    /// The menu key, or Shift+F10: a right click where the keyboard is. Whether it was one.
    fn menu_key(&mut self, win: Win, m: &Msg) -> bool {
        let k = m.vkey();
        let shift = key_down(VK_SHIFT);
        if !(k == VK_APPS.0 && !key_down(VK_MENU) || k == VK_F10.0 && shift) || m.repeated() {
            return false;
        }
        let keyed = self.keyed.filter(|_| self.app.tabs());
        let keyed = keyed.and_then(|k| self.hits.iter().rev().find(|h| h.1 == k).copied());
        let Some(at) = keyed
            .and_then(|h| click_at(&self.hits, h))
            .or(self.app.menu_at())
        else {
            return false;
        };
        let keyed = self.keyed;
        self.down(win, at, Button::Right);
        self.up(win, at, Button::Right);
        self.keyed = keyed;
        true
    }

    fn open_menu(&mut self, win: Win, entries: Vec<menu::Entry>, at: (f32, f32)) {
        if entries.is_empty() {
            return;
        }
        if self.menu.is_none() {
            self.menu = create_menu(&self.menu_class).ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        let d = win.dpi();
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at: win.client_to_screen(dpi::to_px(at.0, d), dpi::to_px(at.1, d)),
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
    }

    fn set_hover(&mut self, win: Win, id: Option<Id>) {
        if id != self.hover {
            self.hover = id;
            win.invalidate();
        }
    }

    fn down(&mut self, win: Win, at: (f32, f32), button: Button) {
        let (x, y) = at;
        self.at = (x, y);
        self.keyed = None;
        let id = find(&self.hits, x, y);
        let (when, (px, py), n) = self.clicks;
        let again = button == Button::Left
            && when.is_some_and(|t| t.elapsed() < twice_within())
            && (x - px).abs() < 4.0
            && (y - py).abs() < 4.0;
        let clicks = if again { n + 1 } else { 1 };
        self.clicks = (Some(Instant::now()), (x, y), clicks);
        win.set_capture();
        self.captured = true;
        let wanted = self.tell(
            win,
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            },
        );
        self.press = id.filter(|_| button == Button::Left && !wanted);
        win.invalidate();
    }

    fn up(&mut self, win: Win, at: (f32, f32), button: Button) {
        let (x, y) = at;
        self.at = (x, y);
        self.captured = false;
        win.release_capture();
        let press = self.press.take();
        self.tell(win, Ev::Up { x, y, button });
        let id = find(&self.hits, x, y);
        if button == Button::Left
            && let Some(id) = id.filter(|_| id == press)
        {
            self.tell(win, Ev::Click(id));
        }
        self.set_hover(win, id);
        win.invalidate();
    }

    /// A key while there is a question: the arrows and Tab go from one choice to the next,
    /// Enter and Space take it, and so does the letter one begins with.
    fn answer(&mut self, win: Win, m: &Msg) -> bool {
        if self.asked.choices.is_empty() {
            return false;
        }
        // Whatever becomes of it: what is asked then is what is drawn next.
        win.invalidate();
        let vk = m.vkey();
        let id = match vk {
            k if k == VK_LEFT.0 || k == VK_RIGHT.0 || k == VK_TAB.0 => {
                let back = k == VK_LEFT.0 || k == VK_TAB.0 && key_down(VK_SHIFT);
                self.asked.step(back);
                return true;
            }
            k if k == VK_RETURN.0 || k == 0x20 => {
                let on = self.asked.on.and_then(|i| self.asked.choices.get(i));
                on.map(|c| c.0)
            }
            0x41..=0x5A if !m.repeated() && !key_down(VK_CONTROL) => {
                self.asked.letter(char::from(vk as u8))
            }
            _ => None,
        };
        self.asked.choices.clear();
        id.is_some_and(|id| {
            self.tell(win, Ev::Click(id));
            true
        })
    }

    fn keep_place(&self, win: Win) {
        if !self.aside && self.app.keeps_place() {
            place::keep(win, self.class);
        }
    }

    fn paint(&mut self, win: Win) {
        let bare = self.app.bare();
        let Host {
            app,
            r,
            st,
            surface,
            caption,
            hits,
            asked,
            hover,
            press,
            keyed,
            opaque,
            ..
        } = self;
        let Some(s) = surface.as_mut() else {
            return win.paint(|| ());
        };
        let drawn = win.paint(|| {
            s.draw(r, |c| {
                frame(app, c, r, st, hits, asked, *hover, *press, *opaque);
                if let Some((at, _)) = hits.iter().rev().find(|h| Some(h.1) == *keyed) {
                    c.stroke_round_rect(at.inset(-1.0, -1.0), 9.0, TEXT, 2.0);
                }
                if !bare {
                    caption.draw(c, win);
                }
            })
        });
        match drawn {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }
}

fn create_menu(class: &str) -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    let class = WindowClass::register(class)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(menu::Menu::new(mailbox.clone())?))?;
    Ok((window, class, mailbox))
}

impl<A: App> WindowHandler for Host<A> {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id == WM_NCHITTEST && self.app.bare() {
            let (sx, sy) = m.point();
            let (x, y) = win.screen_to_client(sx, sy);
            let (w, h) = win.client_size_px();
            let inside = x >= 0 && y >= 0 && x < w as i32 && y < h as i32;
            return inside.then_some(HTCLIENT);
        }
        let Host { caption, hits, .. } = self;
        if let Some(r) = caption.on_message(win, &m, |x, y| find(hits, x, y).is_some()) {
            return Some(r);
        }
        match m.id {
            id if id == glass::changed() && id != 0 => {
                self.opaque = !glass::dress(win);
                win.invalidate();
            }
            WM_CREATE => {
                if let Err(e) = crow_win32::dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                self.opaque = !glass::dress(win);
                self.surface = Some(Surface::new(win, self.backend));
                win.accept_files();
                self.tell(win, Ev::Start);
            }
            WM_GETMINMAXINFO => {
                crate::caption::least(win, &m, self.min);
                return None;
            }
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => self.paint(win),
            WM_SIZE if m.wparam == SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
                self.tell(win, Ev::Hidden);
            }
            WM_SIZE | WM_DISPLAYCHANGE => win.invalidate(),
            WM_MOVE | WM_TIMECHANGE | WM_POWERBROADCAST => {
                self.tell(win, Ev::Posted(m));
                return None;
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
            }
            WM_SETCURSOR if m.over_client() => {
                let (x, y) = self.at;
                cursor::set(self.app.cursor(x, y, self.hover));
                return Some(1);
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let (x, y) = Self::point(win, &m);
                self.at = (x, y);
                let id = find(&self.hits, x, y);
                self.set_hover(win, id);
                self.tell(win, Ev::Move { x, y });
                if self.captured {
                    // Windows does not ask for the pointer while the mouse is captured.
                    cursor::set(self.app.cursor(x, y, id));
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if !self.captured {
                    self.set_hover(win, None);
                    self.tell(win, Ev::Leave);
                }
            }
            WM_CAPTURECHANGED => {
                if std::mem::take(&mut self.captured) {
                    self.press = None;
                    self.tell(win, Ev::Leave);
                    win.invalidate();
                }
            }
            WM_LBUTTONDOWN => self.down(win, Self::point(win, &m), Button::Left),
            WM_LBUTTONUP => self.up(win, Self::point(win, &m), Button::Left),
            WM_RBUTTONDOWN => self.down(win, Self::point(win, &m), Button::Right),
            WM_RBUTTONUP => self.up(win, Self::point(win, &m), Button::Right),
            WM_MBUTTONDOWN => self.down(win, Self::point(win, &m), Button::Middle),
            WM_MBUTTONUP => self.up(win, Self::point(win, &m), Button::Middle),
            // A finger or a pen: a press at once, not only when it is let go again.
            WM_POINTERDOWN | WM_POINTERUP if self.aside => {
                let (x, y) = m.point();
                let (x, y) = win.screen_to_client(x, y);
                let at = (dpi::to_dips(x, win.dpi()), dpi::to_dips(y, win.dpi()));
                match m.id {
                    WM_POINTERDOWN => self.down(win, at, Button::Left),
                    _ => self.up(win, at, Button::Left),
                }
            }
            WM_MOUSEACTIVATE if self.aside => return Some(3), // MA_NOACTIVATE
            // Windows shows where a window goes that never gets the focus only at the end.
            WM_MOVING | WM_SIZING if self.aside => {
                let (l, t, r, b) = m.dragged_to()?;
                win.set_rect_px(l, t, r, b);
                return Some(1);
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let (sx, sy) = m.point();
                let (cx, cy) = win.screen_to_client(sx, sy);
                let d = win.dpi();
                let notches = m.wheel_delta() as f32 / 120.0;
                let across = m.id == WM_MOUSEHWHEEL;
                self.tell(
                    win,
                    Ev::Wheel {
                        x: dpi::to_dips(cx, d),
                        y: dpi::to_dips(cy, d),
                        notches: if across { -notches } else { notches },
                        across,
                    },
                );
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                self.answered = self.answer(win, &m);
                self.eaten = !self.answered && m.id == WM_KEYDOWN && self.stop_key(win, &m);
                if self.eaten {
                    return Some(0);
                }
                let wanted = self.answered || self.tell(win, Ev::Key(m.vkey()));
                if !wanted && self.menu_key(win, &m) {
                    return Some(0);
                }
                self.with_alt = wanted && m.id == WM_SYSKEYDOWN;
                // Ctrl+H is a backspace too, Ctrl+M an Enter: not when it was wanted already.
                self.with_ctrl = wanted && key_down(VK_CONTROL);
                return wanted.then_some(0);
            }
            // Windows would beep: there is no menu with that letter.
            WM_SYSCHAR if self.with_alt => {}
            WM_CHAR if self.answered => {}
            WM_KEYUP => {
                self.tell(win, Ev::KeyUp(m.vkey()));
                return None;
            }
            WM_CHAR => {
                let done = self.eaten || self.with_ctrl && m.wparam < 0x20;
                if let Some(c) = self.half.unit(m.wparam as u16).filter(|_| !done) {
                    self.keyed = None; // writing
                    self.tell(win, Ev::Char(c));
                }
            }
            WM_TIMER => {
                self.tell(win, Ev::Timer(m.wparam));
            }
            WM_DROPFILES => {
                let files = m.dropped_files();
                self.tell(win, Ev::Dropped(files));
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.tell(win, Ev::Focus(m.id == WM_SETFOCUS));
                return None;
            }
            menu::PICKED => {
                self.tell(win, Ev::Picked(m.wparam));
            }
            READY => {
                self.tell(win, Ev::Ready);
            }
            WM_CLOSE => {
                if self.tell(win, Ev::Close) {
                    return Some(0);
                }
                self.keep_place(win);
                return None;
            }
            WM_ENDSESSION if m.wparam != 0 => {
                self.keep_place(win);
                self.tell(win, Ev::End);
            }
            WM_DESTROY => {
                self.tell(win, Ev::End);
                self.menu = None;
                msg::post_quit(0);
            }
            // A button in the window's preview on the taskbar.
            _ if crow_win32::taskbarlist::clicked(&m).is_some() => {
                self.tell(win, Ev::Posted(m));
            }
            id if (WM_APP..0xC000).contains(&id) || id >= 0xC000 => {
                self.tell(win, Ev::Posted(m));
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Opens the app's window and stays until it is closed. `CROWSHELL_TEST_MONITOR=secondary`
/// opens it on the other display without taking focus; without one, not at all.
pub fn run<A: App>(o: Options, r: Renderer, app: A) -> crow_win32::Result<()> {
    open(o, r, app, WindowKind::Normal)
}

/// The same, but the window is minimized at first (what sign-in starts).
pub fn run_minimized<A: App>(o: Options, r: Renderer, app: A) -> crow_win32::Result<()> {
    open_as(o, r, app, WindowKind::Normal, Seen::Minimized)
}

/// The same, but the keyboard stays where it is (an alarm rings).
pub fn run_quietly<A: App>(o: Options, r: Renderer, app: A) -> crow_win32::Result<()> {
    open_as(o, r, app, WindowKind::Normal, Seen::Quietly)
}

/// How a window is seen at first.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    Normally,
    Minimized,
    Quietly,
}

/// The same for a window that stays above the others and never takes the focus. Where it goes
/// is up to the app, at [`Ev::Start`].
pub fn run_aside<A: App>(o: Options, r: Renderer, app: A) -> crow_win32::Result<()> {
    open(o, r, app, WindowKind::Aside)
}

fn open<A: App>(o: Options, r: Renderer, app: A, kind: WindowKind) -> crow_win32::Result<()> {
    open_as(o, r, app, kind, Seen::Normally)
}

fn open_as<A: App>(
    o: Options,
    r: Renderer,
    app: A,
    kind: WindowKind,
    seen: Seen,
) -> crow_win32::Result<()> {
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let host = Host::new(&o, r, app, kind == WindowKind::Aside)?;
    let class = WindowClass::register(o.class)?;
    let opts = WindowOptions {
        title: o.title,
        kind,
        width_dips: o.size.0,
        height_dips: o.size.1,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(host))?;
    let known = match kind {
        WindowKind::Normal => place::restore(&window, o.class),
        _ => None,
    };
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None if seen == Seen::Minimized => window.show_minimized(),
        None if seen == Seen::Quietly => window.win().set_visible(true),
        None if known == Some(true) => window.show_maximized(),
        None => window.show(),
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Draws the app into a PNG, after `prepare` did to it what a user would have.
/// `CROWSHELL_SNAPSHOT_DPI` sets the scale.
pub fn snapshot<A: App>(
    out: &str,
    size: (f32, f32),
    r: &Renderer,
    app: &mut A,
    prepare: impl FnOnce(&mut Driver<'_, A>),
) -> crow_win32::Result<()> {
    let d: u32 = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = crate::snapshot_size(size);
    let st = Styles::new(r)?;
    let mut driver = Driver {
        app,
        r,
        st: &st,
        size,
        mods: Mods::default(),
        hover: None,
        out,
        dpi: d,
        hits: Vec::new(),
        asked: Asked::default(),
    };
    driver.draw()?;
    prepare(&mut driver);
    driver.draw()
}

/// Uses an app as a user would, without a window (snapshots).
pub struct Driver<'a, A: App> {
    pub app: &'a mut A,
    r: &'a Renderer,
    st: &'a Styles,
    size: (f32, f32),
    pub mods: Mods,
    pub hover: Option<Id>,
    out: &'a str,
    dpi: u32,
    hits: Vec<(Rect, Id)>,
    asked: Asked,
}

impl<A: App> Driver<'_, A> {
    pub fn draw(&mut self) -> crow_win32::Result<()> {
        let px = |v| dpi::to_px(v, self.dpi) as u32;
        let (w, h) = (px(self.size.0), px(self.size.1));
        let Driver {
            app,
            r,
            st,
            hover,
            out,
            dpi,
            hits,
            asked,
            ..
        } = self;
        r.snapshot(w, h, *dpi, out, |c| {
            frame(*app, c, r, st, hits, asked, *hover, None, true)
        })
    }

    pub fn tell(&mut self, ev: Ev) -> bool {
        self.tell_asking(ev).0
    }

    /// The same, and the menu it asked for.
    pub fn tell_asking(&mut self, ev: Ev) -> (bool, Option<Vec<menu::Entry>>) {
        let mut cx = Cx {
            win: None,
            r: self.r,
            st: self.st,
            size: self.size,
            mods: self.mods,
            at: (0.0, 0.0),
            hover: self.hover,
            menu: None,
        };
        let wanted = self.app.on(ev, &mut cx);
        (wanted, cx.menu.map(|m| m.0))
    }

    /// What Tab goes through as it was last drawn, in its order: nothing where the app has
    /// Tab to itself.
    pub fn stops(&self) -> Vec<Id> {
        let mut all = Vec::new();
        let app = &*self.app;
        while app.tabs() {
            let now = all.last().copied();
            match next_stop(&self.hits, now, false, |id| app.stops(id)) {
                Some(id) if !all.contains(&id) => all.push(id),
                _ => break,
            }
        }
        all
    }

    /// The menu key, where nothing is reached by Tab: the menu it opens.
    pub fn menu_key(&mut self) -> Option<Vec<menu::Entry>> {
        let (x, y) = self.app.menu_at()?;
        let (id, button) = (find(&self.hits, x, y), Button::Right);
        let down = Ev::Down {
            x,
            y,
            id,
            button,
            clicks: 1,
        };
        let (_, first) = self.tell_asking(down);
        let (_, then) = self.tell_asking(Ev::Up { x, y, button });
        first.or(then)
    }

    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.tell(Ev::Char(c));
        }
    }

    /// Clicks on something that was drawn.
    pub fn click(&mut self, id: Id) {
        let at = self.hits.iter().rev().find(|(_, i)| *i == id);
        let Some((x, y)) = at.map(|(r, _)| (r.x + r.w / 2.0, r.y + r.h / 2.0)) else {
            eprintln!("nothing to click: {id:?}");
            return;
        };
        let (id, button) = (Some(id), Button::Left);
        let down = Ev::Down {
            x,
            y,
            id,
            button,
            clicks: 1,
        };
        let wanted = self.tell(down);
        self.tell(Ev::Up { x, y, button });
        if let Some(id) = id.filter(|_| !wanted) {
            self.tell(Ev::Click(id));
        }
        let _ = self.draw();
    }

    /// Presses the left button, moves through points and lets go.
    pub fn drag(&mut self, points: &[(f32, f32)]) {
        let button = Button::Left;
        let Some((&(x, y), rest)) = points.split_first() else {
            return;
        };
        let id = find(&self.hits, x, y);
        self.tell(Ev::Down {
            x,
            y,
            id,
            button,
            clicks: 1,
        });
        let mut last = (x, y);
        for &(x, y) in rest {
            self.tell(Ev::Move { x, y });
            last = (x, y);
        }
        let (x, y) = last;
        self.tell(Ev::Up { x, y, button });
        let _ = self.draw();
    }
}

/// Draws a part of an app as a picture of its own (premultiplied BGRA), as its window would:
/// for what another thread shows over what it draws itself (a film). `area` is in the
/// window's DIPs, and `f` draws in the window's places; what it notes as hits is forgotten.
pub fn layer(
    r: &Renderer,
    st: &Styles,
    area: Rect,
    dpi: u32,
    hover: Option<Id>,
    f: impl FnOnce(&mut Ui<'_, '_>),
) -> crow_render::Result<crow_render::Pixels> {
    let px = |v: f32| (dpi::to_px(v, dpi).max(1)) as u32;
    let mut hits = Vec::new();
    let mut asked = Asked::default();
    r.pixels(px(area.w), px(area.h), dpi, |c| {
        c.moved(-area.x, -area.y, |c| {
            f(&mut Ui {
                c,
                r,
                st,
                hover,
                down: None,
                opaque: true,
                hits: &mut hits,
                asked: &mut asked,
                clip: None,
            })
        })
    })
}

/// The path snapshots are drawn to, when that is what the program was started for; the
/// arguments that are left in `args`.
pub fn snapshot_arg(args: &mut Vec<String>) -> Option<String> {
    if args.first().is_some_and(|a| a == "--snapshot") && args.len() >= 2 {
        args.remove(0);
        return Some(args.remove(0));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two buttons and a line of text.
    struct Few(std::rc::Rc<std::cell::RefCell<String>>);

    impl App for Few {
        fn draw(&mut self, ui: &mut Ui<'_, '_>) {
            for i in 0..2 {
                let r = Rect::new(20.0, 60.0 + 50.0 * i as f32, 120.0, 34.0);
                ui.button(r, "A button", (1, i), Kind::Normal);
            }
            ui.hit(Rect::new(20.0, 160.0, 200.0, 30.0), (2, 0));
        }

        fn on(&mut self, ev: Ev, _: &mut Cx<'_>) -> bool {
            let mut said = self.0.borrow_mut();
            match ev {
                Ev::Click((1, i)) => said.push_str(&format!("click {i} ")),
                Ev::Char(c) => said.push(c),
                Ev::Key(k) if k == VK_RETURN.0 => said.push_str("enter "),
                Ev::Down {
                    id: Some((_, i)),
                    button: Button::Right,
                    ..
                } => said.push_str(&format!("menu {i} ")),
                // The line takes the press itself, as fields do.
                Ev::Down { id, .. } => return id == Some((2, 0)),
                _ => return false,
            }
            true
        }

        fn tabs(&self) -> bool {
            true
        }

        /// The second button is what is selected.
        fn menu_at(&self) -> Option<(f32, f32)> {
            Some((80.0, 127.0))
        }
    }

    #[test]
    fn questions_are_answered_by_keys() {
        let choice = |i, label: &str, kind| ((1, i), label.to_string(), kind);
        let mut a = Asked {
            choices: vec![
                choice(2, "Cancel", Kind::Normal),
                choice(1, "Don't save", Kind::Normal),
                choice(0, "Save", Kind::Primary),
            ],
            on: None,
        };
        assert_eq!(a.letter('N'), Some((1, 1)));
        assert_eq!(a.letter('S'), Some((1, 0)));
        assert_eq!(a.letter('C'), Some((1, 2)));
        assert_eq!((a.letter('D'), a.letter('X')), (None, None));
        a.step(true);
        assert_eq!(a.on, Some(1));
        a.step(false);
        a.step(false);
        assert_eq!(a.on, Some(0));
        a.choices[2] = choice(0, "Delete", Kind::Danger);
        assert_eq!(a.letter('D'), None);
    }

    #[test]
    fn buttons_are_clicked_by_the_keyboard() {
        let said = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let o = Options {
            class: "CrowShell.TabsTest",
            title: String::new(),
            size: (300.0, 220.0),
            min: (100.0, 100.0),
            caption: 40.0,
            backend: Backend::Software,
        };
        let r = Renderer::new().unwrap();
        let host = Host::new(&o, r, Few(said.clone()), false).unwrap();
        let class = WindowClass::register(o.class).unwrap();
        // Never shown.
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup,
            width_dips: o.size.0,
            height_dips: o.size.1,
            no_redirection_bitmap: false,
        };
        let w = Window::create(&class, &opts, Box::new(host)).unwrap();
        let win = w.win();
        win.post(WM_PAINT, 0, 0);
        msg::handle_waiting();
        let key = |k: u16| {
            win.post(WM_KEYDOWN, k as usize, 1);
            msg::handle_waiting();
            said.take()
        };
        // Before Tab they are the app's; the menu key is for what is selected.
        assert!(key(VK_RETURN.0).starts_with("enter"));
        assert_eq!(key(VK_APPS.0), "menu 1 ");
        assert_eq!(key(VK_TAB.0), "");
        assert_eq!(key(VK_RETURN.0), "click 0 ");
        // Then for what Tab is at.
        assert_eq!(key(VK_APPS.0), "menu 0 ");
        assert_eq!(key(VK_TAB.0), "");
        assert_eq!(key(0x20), "click 1 ");
        assert_eq!(key(0x20), "click 1 ");
        // On the line of text it begins to be written.
        assert_eq!(key(VK_TAB.0), "");
        assert_eq!(key(0x20), "");
        assert_eq!(key(0x20), " ");
        assert!(key(VK_RETURN.0).starts_with("enter"));
        drop(w);
        msg::handle_waiting();
    }

    #[test]
    fn tab_goes_through_what_can_be_clicked() {
        let r = |x: f32, y: f32, w: f32, h: f32| Rect::new(x, y, w, h);
        let id = |n: usize| (1u16, n);
        // A card with a switch at its right end, a button, a scroll bar.
        let mut hits = vec![
            (r(0.0, 0.0, 200.0, 60.0), id(0)),
            (r(150.0, 10.0, 44.0, 40.0), id(1)),
            (r(0.0, 70.0, 100.0, 30.0), id(2)),
            (r(290.0, 0.0, 12.0, 300.0), id(3)),
        ];
        let go = |hits: &[(Rect, Id)], now, back| next_stop(hits, now, back, |_| true);
        assert_eq!(go(&hits, None, false), Some(id(0)));
        assert_eq!(go(&hits, Some(id(0)), false), Some(id(1)));
        assert_eq!(go(&hits, Some(id(2)), false), Some(id(0)));
        assert_eq!(go(&hits, Some(id(0)), true), Some(id(2)));
        assert_eq!(go(&hits, None, true), Some(id(2)));
        // What is gone starts over.
        assert_eq!(go(&hits, Some(id(9)), false), Some(id(0)));
        assert_eq!((go(&[], None, false), go(&[], None, true)), (None, None));
        // A question: only its answers.
        hits.push((r(0.0, 0.0, 300.0, 300.0), SCRIM));
        hits.push((r(50.0, 200.0, 80.0, 34.0), id(7)));
        hits.push((r(140.0, 200.0, 80.0, 34.0), id(8)));
        assert_eq!(go(&hits, Some(id(0)), false), Some(id(7)));
        assert_eq!(go(&hits, Some(id(8)), false), Some(id(7)));
        // Not where the app says it doesn't stop; a question's answers always.
        let not_1 = |h: &[(Rect, Id)], now| next_stop(h, now, false, |i| i != id(1));
        assert_eq!(not_1(&hits[..4], Some(id(0))), Some(id(2)));
        let not_7 = |h: &[(Rect, Id)], now| next_stop(h, now, false, |i| i != id(7));
        assert_eq!(not_7(&hits, Some(id(8))), Some(id(7)));
        // A click lands on it, not on what covers its middle.
        let covered = [
            (r(0.0, 0.0, 100.0, 20.0), id(0)),
            (r(30.0, 0.0, 40.0, 20.0), id(1)),
        ];
        assert_eq!(click_at(&covered, covered[0]), Some((10.0, 10.0)));
        assert_eq!(click_at(&covered, covered[1]), Some((50.0, 10.0)));
    }
}
