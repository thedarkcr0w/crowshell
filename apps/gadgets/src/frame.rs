//! A gadget's window: a small layered window on the desktop. It moves the gadget with the
//! mouse (snapping to edges and other gadgets), shows the buttons beside it while the mouse
//! is over it, has its menu, and keeps its place.
//!
//! The window is larger than the gadget by [`MARGIN`] on every side, for the shadow and the
//! buttons; what is clear there lets clicks through. A gadget's size (Small, Medium, Large)
//! is a higher DPI it is drawn at, so it stays sharp.

use std::rc::Rc;

use crow_render::{Canvas, Color, Frame as Drawn, LayeredSurface, Rect};
use crow_ui::menu::{self, Entry, Placement};
use crow_win32::input::{Pointer, set_pointer};
use crow_win32::msg::*;
use crow_win32::{Layer, Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Grab, Kit, Look, TOLD, TOLD_END, Type, choice, submenu, white,
};
use crate::host::{self, Shared};
use crate::place::{self, Place};
use crate::store::{Item, OPACITIES, SIZES};

/// Shows the window; posted to itself once it is made.
const START: u32 = WM_APP + 50;
/// The gadget should look again ([`Gadget::wake`]); from the host.
pub const WAKE: u32 = WM_APP + 51;
/// Come in front of other windows (`wparam` 1), or go back; from the host.
pub const RAISE: u32 = WM_APP + 52;
/// The layout is edited now, or not any more; from the host.
pub const EDITING: u32 = WM_APP + 55;
/// Show the options; from the gadget.
pub const OPTIONS: u32 = WM_APP + 56;
/// Draw again: the wallpaper is another one; from the host.
pub const DRAW: u32 = WM_APP + 57;

/// What the gadget asked of the PC is there ([`Gadget::fresh`]); from the host.
pub const FRESH: u32 = WM_APP + 53;

/// Take clicks (`wparam` 1) even if they go through otherwise; from the host.
pub const TOUCH: u32 = WM_APP + 54;

const MARGIN: f32 = 36.0;
/// How far the mouse moves before a press is a drag, in pixels.
const SLACK: i32 = 4;
/// The mouse left: the buttons go away a little later.
const T_LEAVE: usize = 900;
const LEAVE_MS: u32 = 350;

const STRIP_W: f32 = 22.0;
const STRIP_GAP: f32 = 4.0;

const M_TOP: usize = 1;
const M_ADD: usize = 2;
const M_CLOSE: usize = 3;
const M_EDIT: usize = 5;
const M_LOCK: usize = 6;
const M_OPTIONS: usize = 7;
const M_THROUGH: usize = 4;
/// In a gadget's settings: clicks go through it.
const THROUGH: &str = "through";
const M_SIZE: usize = 10;
const M_OPACITY: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Close,
    Size,
    Settings,
    Handle,
}

/// The buttons beside a gadget. They keep their size whatever the gadget's.
pub struct Strip {
    bar: Rect,
    buttons: Vec<(Rect, Button)>,
    /// The gadget's DIPs for one of its window's.
    u: f32,
}

impl Strip {
    /// On the gadget's left when there is no room on its right.
    pub fn new(g: &dyn Gadget, left: bool, u: f32) -> Self {
        let mut kinds = vec![Button::Close, Button::Size];
        if g.has_settings() {
            kinds.push(Button::Settings);
        }
        kinds.push(Button::Handle);
        let w = STRIP_W * u;
        let x = if left {
            -STRIP_GAP * u - w
        } else {
            g.size().0 + STRIP_GAP * u
        };
        Self {
            bar: Rect::new(x, 0.0, w, (kinds.len() as f32 * 20.0 + 4.0) * u),
            buttons: kinds
                .into_iter()
                .enumerate()
                .map(|(i, b)| {
                    let y = (2.0 + i as f32 * 20.0) * u;
                    (Rect::new(x + u, y, w - 2.0 * u, 20.0 * u), b)
                })
                .collect(),
            u,
        }
    }

    fn at(&self, (x, y): (f32, f32)) -> Option<Button> {
        let hit = self.buttons.iter().find(|(r, _)| r.contains(x, y));
        hit.map(|(_, b)| *b)
    }

    pub fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, hot: Option<Button>) {
        let (bar, u) = (self.bar, self.u);
        c.fill_round_rect(bar, 7.0 * u, Color::rgba(24, 26, 32, 0.82));
        c.stroke_round_rect(bar.inset(0.5 * u, 0.5 * u), 6.5 * u, white(0.18), u);
        for (r, b) in &self.buttons {
            let hot = hot == Some(*b);
            if hot {
                let color = match b {
                    Button::Close => Color::rgba(196, 43, 28, 1.0),
                    _ => white(0.18),
                };
                c.fill_round_rect(r.inset(u, u), 5.0 * u, color);
            }
            let color = white(if hot { 1.0 } else { 0.8 });
            let glyph = match b {
                Button::Close => "\u{E8BB}",
                Button::Size => "\u{E740}",
                Button::Settings => "\u{E90F}",
                Button::Handle => {
                    for (dx, dy) in (0..6).map(|i| ((i % 2) as f32, (i / 2) as f32)) {
                        let x = r.x + r.w / 2.0 + (dx * 4.0 - 2.0) * u;
                        let y = r.y + r.h / 2.0 + (dy * 4.0 - 4.0) * u;
                        c.fill_ellipse(x, y, u, u, color);
                    }
                    continue;
                }
            };
            let size = if *b == Button::Close { 8.5 } else { 10.0 };
            kit.text(c, glyph, Type::glyph(size * u), *r, color);
        }
    }
}

enum Press {
    Button(Button),
    Click(Option<u32>),
    Take,
    Move {
        /// From the gadget's corner to the mouse, in pixels.
        grab: (i32, i32),
        from: (i32, i32),
        moved: bool,
        hit: Option<u32>,
    },
    Resize {
        from: (i32, i32),
        size: (f32, f32),
    },
    /// Made larger or smaller by a corner: right or left, lower or upper.
    Scale {
        right: bool,
        bottom: bool,
        body: PxRect,
        /// Percent, and in DIPs.
        size: u32,
        dips: (f32, f32),
    },
}

pub struct Frame {
    id: u32,
    shared: Rc<Shared>,
    item: Item,
    gadget: Box<dyn Gadget>,
    surface: Option<LayeredSurface>,
    /// Where to appear, for a gadget that was dragged here (its center) or just added.
    drop_at: Option<(i32, i32)>,
    /// To stand in a column at the left or right edge of a display.
    pub column: Option<(place::Screen, bool)>,
    /// Take the keyboard when it appears.
    take_focus: bool,
    /// The gadget's top left corner on the screens.
    at: (i32, i32),
    /// The size it was last drawn at (DIPs).
    size: (f32, f32),
    look: Look,
    button: Option<Button>,
    press: Option<Press>,
    tracking: bool,
    /// It has the keyboard and came in front of other windows for it.
    raised: bool,
}

impl Frame {
    pub fn new(
        id: u32,
        shared: Rc<Shared>,
        item: Item,
        drop_at: Option<(i32, i32)>,
        take_focus: bool,
    ) -> Self {
        let gadget = item.kind.make(&shared.kit, &item.opts);
        Self {
            id,
            shared,
            item,
            gadget,
            surface: None,
            drop_at,
            column: None,
            take_focus,
            at: (0, 0),
            size: (0.0, 0.0),
            look: Look::default(),
            button: None,
            press: None,
            tracking: false,
            raised: false,
        }
    }

    /// The DPI the gadget is drawn at.
    fn dpi(&self, win: Win) -> u32 {
        (win.dpi() * self.item.size / 100).max(1)
    }

    /// Pixels around the gadget.
    fn margin(win: Win) -> i32 {
        dpi::to_px(MARGIN, win.dpi())
    }

    fn size_px(&self, win: Win) -> (i32, i32) {
        let (w, h) = self.gadget.size();
        let d = self.dpi(win);
        (dpi::to_px(w, d), dpi::to_px(h, d))
    }

    /// Where the gadget is, in pixels.
    fn body(&self, win: Win) -> PxRect {
        place::rect_at(self.at, self.size_px(win))
    }

    fn window_rect(&self, win: Win) -> PxRect {
        let (b, m) = (self.body(win), Self::margin(win));
        PxRect {
            left: b.left - m,
            top: b.top - m,
            right: b.right + m,
            bottom: b.bottom + m,
        }
    }

    /// Other gadgets' places.
    fn others(&self) -> Vec<PxRect> {
        self.shared
            .bodies
            .borrow()
            .iter()
            .filter(|(id, _)| **id != self.id)
            .map(|(_, r)| *r)
            .collect()
    }

    /// Runs `f` on the gadget, then does what it asked for.
    fn with<R>(&mut self, win: Win, f: impl FnOnce(&mut dyn Gadget, &mut Cx<'_>) -> R) -> R {
        let shared = self.shared.clone();
        let body = self.body(win);
        let scale = self.dpi(win) as f32 / 96.0;
        let mut cx = Cx {
            win,
            kit: &shared.kit,
            opts: &mut self.item.opts,
            shared: &shared,
            id: self.id,
            body,
            scale,
            redraw: false,
            redraw_part: false,
            save: false,
        };
        let r = f(&mut *self.gadget, &mut cx);
        let (redraw, part, save) = (cx.redraw, cx.redraw_part, cx.save);
        if save {
            self.save();
        }
        if self.gadget.size() != self.size {
            if self.press.is_none()
                && let Some(p) = &self.item.place
                && let Some(at) = p.resolve(self.size_px(win), &place::screens())
            {
                self.at = at; // from the edges it keeps to
            }
            self.settle(win);
            self.render(win);
        } else if redraw || (part && !self.render_part(win)) {
            self.render(win);
        }
        r
    }

    /// Draws only the part of the gadget that changes, over the last frame. `false`: all of
    /// it has to be drawn.
    fn render_part(&mut self, win: Win) -> bool {
        let Some(part) = self
            .gadget
            .part()
            .filter(|_| !self.look.over && !self.shared.editing.get())
        else {
            return false;
        };
        let (rect, d) = (self.window_rect(win), self.dpi(win));
        let off = dpi::to_dips(Self::margin(win), d);
        let Some(mut surface) = self.surface.take() else {
            return false;
        };
        let look = Look {
            part: true,
            ..self.look
        };
        let started = std::time::Instant::now();
        let r = surface.draw_part(rect, d, part.offset(off, off), |c| {
            c.set_origin(off, off);
            self.gadget.draw(c, &self.shared.kit, look);
            c.set_origin(0.0, 0.0);
        });
        if self.shared.trace {
            let name = self.item.kind.name();
            eprintln!("{name}: part of a frame in {:?}", started.elapsed());
        }
        self.surface = Some(surface);
        matches!(r, Ok(Drawn::Presented | Drawn::Empty))
    }

    fn save(&self) {
        self.shared.store.borrow_mut().update(self.id, &self.item);
    }

    fn start(&mut self, win: Win) {
        let screens = place::screens();
        let Some(main) = screens.first() else {
            eprintln!("no display for a gadget");
            return;
        };
        // On its display first, so that the window knows that display's DPI.
        let near = match (self.drop_at, &self.item.place) {
            _ if let Some((s, _)) = &self.column => (s.work.left, s.work.top),
            (Some(p), _) => p,
            (None, Some(p)) => p.resolve((0, 0), &screens).unwrap_or((0, 0)),
            (None, None) => (main.work.left, main.work.top),
        };
        win.set_rect_px(near.0, near.1, near.0 + 1, near.1 + 1);
        let size = self.size_px(win);
        let fresh = self.item.place.is_none();
        self.at = match (self.drop_at, &self.item.place) {
            _ if let Some((s, left)) = &self.column => {
                place::column(size, s, &self.others(), *left)
            }
            (Some((x, y)), _) => {
                let at = place::rect_at((x - size.0 / 2, y - size.1 / 2), size);
                place::snap(at, &screens, &self.others())
            }
            (None, Some(p)) => p.resolve(size, &screens).unwrap_or(near),
            (None, None) => place::free(size, main, &self.others()),
        };
        if fresh {
            self.keep_place(win);
        }
        self.settle(win);
        self.with(win, |g, cx| g.start(cx));
        self.render(win);
        win.set_visible(!self.shared.hidden);
        win.set_layer(self.layer());
        if self.shared.editing.get() {
            self.raise(win, true);
        }
        self.let_through(win, true);
        if self.take_focus && std::env::var_os("CROWSHELL_TEST_MONITOR").is_none() {
            // The messages of it come while this one is being handled.
            if win.show_and_activate() {
                self.raise(win, true);
                self.set_focus(win, true);
            }
        }
    }

    /// Notes where the gadget is, for others to snap to.
    fn settle(&mut self, win: Win) {
        self.size = self.gadget.size();
        let body = self.body(win);
        self.shared.bodies.borrow_mut().insert(self.id, body);
    }

    /// Remembers where the gadget is.
    fn keep_place(&mut self, win: Win) {
        if let Some(p) = Place::of(self.body(win), &place::screens()) {
            self.item.place = Some(p);
            self.save();
        }
    }

    /// Goes back to its place, after the displays changed.
    fn go_back(&mut self, win: Win) {
        let Some(p) = &self.item.place else { return };
        let screens = place::screens();
        let Some(near) = p.resolve((0, 0), &screens) else {
            return;
        };
        if place::screen_at(&screens, near.0, near.1)
            != place::screen_at(&screens, self.at.0, self.at.1)
        {
            win.set_rect_px(near.0, near.1, near.0 + 1, near.1 + 1);
        }
        if let Some(at) = p.resolve(self.size_px(win), &screens) {
            self.at = at;
        }
        self.settle(win);
        // Often it was there already.
        if win.hwnd().rect() != Some(self.window_rect(win)) {
            self.render(win);
        }
    }

    fn layer(&self) -> Layer {
        if self.item.top {
            Layer::Topmost
        } else if self.raised {
            Layer::Front
        } else {
            Layer::Desktop
        }
    }

    /// In front of other windows, or back on the desktop.
    fn raise(&mut self, win: Win, on: bool) {
        self.raised = on;
        win.set_layer(self.layer());
        self.let_through(win, !on);
    }

    /// Lets clicks through, if the user wants that of this gadget.
    fn let_through(&self, win: Win, on: bool) {
        let on = on && !self.shared.editing.get();
        win.set_click_through(on && self.item.opts.is_on(THROUGH, false));
    }

    fn set_focus(&mut self, win: Win, on: bool) {
        if self.look.focus != on {
            self.look.focus = on;
            self.with(win, |g, cx| g.focus(cx, on));
            self.render(win);
        }
    }

    fn render(&mut self, win: Win) {
        let body = self.body(win);
        if let Some(i) = self.gadget.ink() {
            i.dark = i.plain && crate::behind::is_light(body);
        }
        let rect = self.window_rect(win);
        let d = self.dpi(win);
        let off = dpi::to_dips(Self::margin(win), d);
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::seldom(win));
        let alpha = if self.look.over || self.look.focus {
            255
        } else {
            (u32::from(self.item.opacity) * 255 / 100) as u8
        };
        surface.set_presentation(alpha, 0);
        let started = std::time::Instant::now();
        for _ in 0..2 {
            let r = surface.draw(&self.shared.kit.r, rect, d, |c| self.draw(c, win, off));
            match r {
                Ok(Drawn::DeviceLost) => continue,
                Ok(_) => break,
                Err(e) => {
                    eprintln!("gadget draw failed: {e}");
                    break;
                }
            }
        }
        if self.shared.trace {
            let name = self.item.kind.name();
            eprintln!(
                "{name}: frame {} in {:?}",
                surface.frames(),
                started.elapsed()
            );
        }
        self.surface = Some(surface);
        win.place_picture();
    }

    /// The edges of a gadget that is edited, and its corners to take hold of.
    fn draw_edges(&self, c: &mut Canvas<'_>) {
        let u = 100.0 / self.item.size as f32;
        let r = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        let hot = self.look.over;
        c.fill_rect(r, white(if hot { 0.09 } else { 0.03 }));
        let edge = r.inset(-u, -u);
        c.stroke_round_rect(edge, 3.0 * u, Color::rgba(0, 0, 0, 0.45), 3.0 * u);
        let line = crow_theme::ACCENT.with_alpha(if hot { 1.0 } else { 0.75 });
        c.stroke_round_rect(edge, 3.0 * u, line, 1.5 * u);
        for (x, y) in [
            (r.x, r.y),
            (r.right(), r.y),
            (r.x, r.bottom()),
            (r.right(), r.bottom()),
        ] {
            c.fill_ellipse(x, y, 6.0 * u, 6.0 * u, Color::rgba(0, 0, 0, 0.45));
            c.fill_ellipse(x, y, 5.0 * u, 5.0 * u, white(1.0));
            c.fill_ellipse(x, y, 3.0 * u, 3.0 * u, crow_theme::ACCENT);
        }
    }

    /// The corner at a point: right or left, lower or upper.
    fn corner(&self, (x, y): (f32, f32)) -> Option<(bool, bool)> {
        let near = 13.0 * 100.0 / self.item.size as f32;
        let (w, h) = self.size;
        [(false, false), (true, false), (false, true), (true, true)]
            .into_iter()
            .find(|(right, bottom)| {
                let (cx, cy) = (if *right { w } else { 0.0 }, if *bottom { h } else { 0.0 });
                (x - cx).hypot(y - cy) < near
            })
    }

    fn open_options(&self, win: Win) {
        if self.shared.hidden {
            return;
        }
        crate::options::open(crate::options::Target {
            win: Some(win),
            id: self.id,
            kind: self.item.kind,
            opts: self.item.opts.clone(),
            size: self.item.size,
            opacity: self.item.opacity,
            top: self.item.top,
            body: self.body(win),
        });
    }

    /// Settings were changed in the options.
    fn changed(&mut self, win: Win) {
        use crate::options::{OPACITY, SIZE, TOP};
        let mut own = false;
        for (key, value) in crate::options::changes(self.id) {
            let n = value.as_deref().and_then(|v| v.parse::<f32>().ok());
            match key.as_str() {
                SIZE => {
                    if let Some(n) = n {
                        self.set_size(win, (n as u32).clamp(50, 400));
                    }
                }
                OPACITY => self.item.opacity = n.unwrap_or(100.0).clamp(10.0, 100.0) as u8,
                TOP => {
                    self.item.top = value.as_deref() == Some("yes");
                    win.set_layer(self.layer());
                }
                k => {
                    match value {
                        Some(v) => self.item.opts.set(k, v),
                        None => self.item.opts.remove(k),
                    }
                    own = true;
                }
            }
        }
        if own {
            self.with(win, |g, cx| g.reload(cx));
            self.let_through(win, true);
        }
        self.save();
        self.render(win);
    }

    fn draw(&self, c: &mut Canvas<'_>, win: Win, off: f32) {
        let editing = self.shared.editing.get();
        let strip = self.strip(win).filter(|_| !editing);
        c.set_origin(off, off);
        if self.look.over || self.gadget.solid() {
            // Nearly nothing, but enough for the mouse to stay over the gadget on its way to
            // the buttons.
            let hold = Color::rgba(0, 0, 0, 0.008);
            c.fill_rect(Rect::new(0.0, 0.0, self.size.0, self.size.1), hold);
            if let Some(s) = strip.as_ref().filter(|_| self.look.over) {
                c.fill_rect(s.bar.inset(-STRIP_GAP - 1.0, 0.0), hold);
            }
        }
        self.gadget.draw(c, &self.shared.kit, self.look);
        if self.look.over
            && let Some(s) = strip
        {
            s.draw(c, &self.shared.kit, self.button);
        }
        if editing {
            self.draw_edges(c);
        }
        c.set_origin(0.0, 0.0);
    }

    fn strip(&self, win: Win) -> Option<Strip> {
        if self.gadget.own_buttons() {
            return None;
        }
        let body = self.body(win);
        let room = dpi::to_px(STRIP_W + STRIP_GAP, win.dpi());
        let left = monitor::containing(body.right - 1, body.top)
            .is_some_and(|m| body.right + room > m.monitor.right);
        let u = 100.0 / self.item.size as f32;
        Some(Strip::new(&*self.gadget, left, u))
    }

    /// A point of the window, in the gadget's DIPs.
    fn point(&self, win: Win, (x, y): (i32, i32)) -> (f32, f32) {
        let (d, m) = (self.dpi(win), Self::margin(win));
        (dpi::to_dips(x - m, d), dpi::to_dips(y - m, d))
    }

    fn button_at(&self, win: Win, p: (f32, f32)) -> Option<Button> {
        self.strip(win)?.at(p)
    }

    fn inside(&self, (x, y): (f32, f32)) -> bool {
        Rect::new(0.0, 0.0, self.size.0, self.size.1).contains(x, y)
    }

    fn hit(&self, p: (f32, f32)) -> Option<u32> {
        if self.inside(p) {
            self.gadget.hit(p.0, p.1)
        } else {
            None
        }
    }

    fn mouse_moved(&mut self, win: Win, at: (i32, i32)) {
        if !self.tracking {
            self.tracking = true;
            win.track_mouse_leave();
        }
        let p = self.point(win, at);
        match &mut self.press {
            Some(Press::Move {
                grab, from, moved, ..
            }) => {
                let Some((x, y)) = monitor::cursor() else {
                    return;
                };
                if !*moved && (x - from.0).abs().max((y - from.1).abs()) < SLACK {
                    return;
                }
                if self.shared.locked() && !self.shared.editing.get() {
                    return;
                }
                *moved = true;
                let to = (x - grab.0, y - grab.1);
                self.move_to(win, to);
                return;
            }
            Some(Press::Resize { from, size }) => {
                let (from, size) = (*from, *size);
                let Some((x, y)) = monitor::cursor() else {
                    return;
                };
                let d = self.dpi(win);
                let w = size.0 + dpi::to_dips(x - from.0, d);
                let h = size.1 + dpi::to_dips(y - from.1, d);
                self.with(win, |g, cx| g.resize(cx, w, h));
                return;
            }
            Some(Press::Scale { .. }) => return self.scale_to(win),
            Some(Press::Take) => {
                self.with(win, |g, cx| g.drag(cx, p.0, p.1));
                return;
            }
            Some(Press::Button(_) | Press::Click(_)) | None => {}
        }
        win.kill_timer(T_LEAVE);
        let editing = self.shared.editing.get();
        let button = self.button_at(win, p).filter(|_| !editing);
        let look = Look {
            over: true,
            hot: if button.is_none() && !editing {
                self.hit(p)
            } else {
                None
            },
            ..self.look
        };
        if look != self.look || button != self.button {
            self.look = look;
            self.button = button;
            self.render(win);
        }
    }

    /// The corner that is held went to where the mouse is.
    fn scale_to(&mut self, win: Win) {
        let Some(Press::Scale {
            right,
            bottom,
            body,
            size,
            dips,
        }) = self.press
        else {
            return;
        };
        let Some((x, y)) = monitor::cursor() else {
            return;
        };
        // From the corner across, which stays.
        let far = (
            if right { body.left } else { body.right },
            if bottom { body.top } else { body.bottom },
        );
        let w = (if right { x - far.0 } else { far.0 - x }).max(8) as f32;
        let h = (if bottom { y - far.1 } else { far.1 - y }).max(8) as f32;
        match self.gadget.free_size() {
            Some((least, most)) => {
                let k = dips.0 / body.width().max(1) as f32;
                let w = (w * k).clamp(least.0, most.0);
                let h = (h * k).clamp(least.1, most.1);
                self.with(win, |g, cx| g.resize(cx, w, h));
            }
            None => {
                let k = (w / body.width().max(1) as f32).max(h / body.height().max(1) as f32);
                self.item.size = ((size as f32 * k).round() as u32).clamp(50, 400);
            }
        }
        let (w, h) = self.size_px(win);
        self.at = (
            if right { far.0 } else { far.0 - w },
            if bottom { far.1 } else { far.1 - h },
        );
        self.settle(win);
        self.render(win);
    }

    fn move_to(&mut self, win: Win, to: (i32, i32)) {
        let at = place::rect_at(to, self.size_px(win));
        // Alt: exactly there.
        self.at = if key_down(VK_MENU) {
            to
        } else if self.shared.editing.get() {
            let screens = place::screens();
            let a = place::align(at, &screens, &self.others(), self.shared.grid());
            let mid = ((at.left + at.right) / 2, (at.top + at.bottom) / 2);
            if let Some(s) = place::screen_at(&screens, mid.0, mid.1)
                && !self.shared.hidden
            {
                let mut g = self.shared.guides.borrow_mut();
                g.show(&self.shared.kit, a.x, a.y, s.whole);
            }
            a.at
        } else {
            place::snap(at, &place::screens(), &self.others())
        };
        let before = win.dpi();
        let r = self.window_rect(win);
        win.set_rect_px(r.left, r.top, r.right, r.bottom);
        if win.dpi() != before {
            self.render(win); // on a display with another scale
        }
    }

    fn pressed(&mut self, win: Win, at: (i32, i32)) {
        let p = self.point(win, at);
        let Some(cursor) = monitor::cursor() else {
            return;
        };
        let moving = |hit| Press::Move {
            grab: (cursor.0 - self.at.0, cursor.1 - self.at.1),
            from: cursor,
            moved: false,
            hit,
        };
        let editing = self.shared.editing.get();
        let press = match self.button_at(win, p).filter(|_| !editing) {
            None if editing => match self.corner(p) {
                Some((right, bottom)) => Press::Scale {
                    right,
                    bottom,
                    body: self.body(win),
                    size: self.item.size,
                    dips: self.size,
                },
                None if self.inside(p) => moving(None),
                None => return,
            },
            Some(Button::Handle) => moving(None),
            Some(b) => Press::Button(b),
            None if !self.inside(p) => return,
            None => {
                let hit = self.hit(p);
                let moving = moving(hit);
                let size = self.size;
                match self.with(win, |g, cx| g.grab(cx, hit, p.0, p.1)) {
                    Grab::Move => moving,
                    Grab::Click => Press::Click(hit),
                    Grab::Take => Press::Take,
                    Grab::Resize => Press::Resize { from: cursor, size },
                }
            }
        };
        self.press = Some(press);
        win.set_capture();
    }

    fn released(&mut self, win: Win, at: (i32, i32)) {
        let Some(press) = self.press.take() else {
            return;
        };
        win.release_capture();
        let p = self.point(win, at);
        self.shared.guides.borrow_mut().hide();
        match press {
            Press::Move { moved: false, .. } if self.shared.editing.get() => {}
            Press::Scale { .. } => {
                self.settle(win);
                self.keep_place(win);
                self.save();
                self.render(win);
            }
            Press::Button(b) if self.button_at(win, p) == Some(b) => self.pushed(win, b),
            Press::Button(_) | Press::Take => {}
            Press::Click(hit) => {
                if self.hit(p) == hit {
                    self.with(win, |g, cx| g.click(cx, hit));
                }
            }
            Press::Move {
                moved: false, hit, ..
            } => self.with(win, |g, cx| g.click(cx, hit)),
            Press::Move { .. } | Press::Resize { .. } => {
                self.settle(win);
                self.keep_place(win);
                self.render(win);
            }
        }
    }

    fn pushed(&mut self, win: Win, b: Button) {
        match b {
            Button::Close => self.ask_close(),
            Button::Size => {
                let i = SIZES.iter().position(|(n, _)| *n == self.item.size);
                let next = SIZES[i.map_or(0, |i| (i + 1) % SIZES.len())].0;
                self.set_size(win, next);
            }
            Button::Settings if !self.gadget.controls(&self.item.opts).is_empty() => {
                self.open_options(win);
            }
            Button::Settings => {
                let entries = self.gadget.settings(&self.item.opts);
                let b = self.body(win);
                self.open_menu(win, entries, (b.right, b.top));
            }
            Button::Handle => {}
        }
    }

    fn ask_close(&self) {
        if let Some(h) = self.shared.host.get() {
            h.post(host::CLOSE, self.id as usize, 0);
        }
    }

    fn set_size(&mut self, win: Win, size: u32) {
        self.item.size = size;
        // It grows from the edges it keeps to.
        let after = self.size_px(win);
        let place = self.item.place.as_ref();
        if let Some(at) = place.and_then(|p| p.resolve(after, &place::screens())) {
            self.at = at;
        }
        self.settle(win);
        self.keep_place(win);
        self.render(win);
    }

    fn whole_menu(&self) -> Vec<Entry> {
        let item = |id, glyph, label: &str| Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let mut v = Vec::new();
        if !self.gadget.controls(&self.item.opts).is_empty() {
            v.push(item(M_OPTIONS, '\u{E713}', "Options"));
        }
        let own = self.gadget.settings(&self.item.opts);
        if self.gadget.has_settings() && !(own.is_empty() && v.is_empty()) {
            v.extend(own);
            v.push(Entry::Separator);
        }
        if !self.gadget.own_buttons() {
            let sizes = SIZES.iter().enumerate();
            v.push(submenu(
                '\u{E740}',
                "Size",
                sizes
                    .map(|(i, (n, name))| choice(M_SIZE + i, name, self.item.size == *n))
                    .collect(),
            ));
        }
        let steps = OPACITIES.iter().enumerate();
        v.push(submenu(
            '\u{E793}',
            "Opacity",
            steps
                .map(|(i, n)| choice(M_OPACITY + i, &format!("{n} %"), self.item.opacity == *n))
                .collect(),
        ));
        v.push(choice(M_TOP, "Always on top", self.item.top));
        let through = self.item.opts.is_on(THROUGH, false);
        let label = "Clicks go through it, unless Gadgets is open";
        v.push(choice(M_THROUGH, label, through));
        v.push(Entry::Separator);
        v.push(item(M_EDIT, '\u{E70F}', "Edit layout"));
        v.push(choice(M_LOCK, "Lock all gadgets", self.shared.locked()));
        v.push(item(M_ADD, '\u{E710}', "Add gadgets"));
        v.push(item(M_CLOSE, '\u{E8BB}', "Close gadget"));
        v
    }

    fn open_menu(&mut self, win: Win, entries: Vec<Entry>, at: (i32, i32)) {
        if let Some((menu, mailbox)) = self.shared.menu() {
            *mailbox.borrow_mut() = Some(menu::Request {
                entries,
                at,
                placement: Placement::AtCursor,
                reply_to: win,
            });
            menu.post(menu::SHOW, 0, 0);
        }
    }

    fn picked(&mut self, win: Win, id: usize) {
        match id {
            M_TOP => {
                self.item.top = !self.item.top;
                self.save();
                win.set_layer(self.layer());
            }
            M_THROUGH => {
                let on = !self.item.opts.is_on(THROUGH, false);
                self.item.opts.set_on(THROUGH, on);
                self.save();
                self.let_through(win, true);
            }
            M_ADD => crate::gallery::launch(),
            M_OPTIONS => self.open_options(win),
            M_EDIT => {
                if let Some(h) = self.shared.host.get() {
                    h.post(host::EDIT, 0, 0);
                }
            }
            M_LOCK => {
                let on = !self.shared.locked();
                self.shared
                    .set_desktop("lock", if on { "yes" } else { "no" });
            }
            M_CLOSE => self.ask_close(),
            id if id >= FIRST_ID => self.with(win, |g, cx| g.pick(cx, id)),
            id => {
                if let Some((n, _)) = id.checked_sub(M_SIZE).and_then(|i| SIZES.get(i)) {
                    self.set_size(win, *n);
                } else if let Some(n) = id.checked_sub(M_OPACITY).and_then(|i| OPACITIES.get(i)) {
                    self.item.opacity = *n;
                    self.save();
                    self.render(win);
                }
            }
        }
    }
}

impl WindowHandler for Frame {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        /// `WM_SETTINGCHANGE` for a new work area (`SPI_SETWORKAREA`).
        const WORK_AREA: usize = 0x2F;
        /// `WM_DEVICECHANGE`: a drive came or went (`DBT_DEVICEARRIVAL`,
        /// `DBT_DEVICEREMOVECOMPLETE`).
        const DRIVES: [usize; 2] = [0x8000, 0x8004];
        match m.id {
            WM_CREATE => win.post(START, 0, 0),
            START => self.start(win),
            WAKE => self.with(win, |g, cx| g.wake(cx)),
            FRESH => self.with(win, |g, cx| {
                let now = cx.shared.live.now();
                g.fresh(cx, &now);
            }),
            RAISE => {
                if !self.look.focus {
                    self.raise(win, m.wparam != 0);
                }
            }
            TOUCH => self.let_through(win, m.wparam == 0),
            EDITING => {
                self.look.hot = None;
                self.button = None;
                self.raise(win, m.wparam != 0);
                self.render(win);
            }
            OPTIONS => self.open_options(win),
            DRAW => {
                if self.gadget.ink().is_some() {
                    self.render(win);
                }
            }
            crate::options::CHANGED => self.changed(win),
            id if id == crow_ui::glass::changed() && id != 0 => {
                crow_ui::glass::load();
                self.render(win);
            }
            WM_PAINT => win.paint(|| ()),
            WM_ERASEBKGND => return Some(1),
            WM_MOUSEMOVE => self.mouse_moved(win, m.point()),
            WM_MOUSELEAVE => {
                self.tracking = false;
                win.set_timer(T_LEAVE, LEAVE_MS);
            }
            WM_TIMER if m.wparam == T_LEAVE => {
                win.kill_timer(T_LEAVE);
                if self.press.is_none() && !self.tracking && self.look.over {
                    self.look.over = false;
                    self.look.hot = None;
                    self.button = None;
                    self.render(win);
                }
            }
            WM_TIMER => self.with(win, |g, cx| g.timer(cx, m.wparam)),
            WM_LBUTTONDOWN => self.pressed(win, m.point()),
            WM_LBUTTONUP => self.released(win, m.point()),
            WM_LBUTTONDBLCLK => {
                let p = self.point(win, m.point());
                if self.shared.editing.get() {
                    if !self.gadget.controls(&self.item.opts).is_empty() {
                        self.open_options(win);
                    }
                } else if self.button_at(win, p).is_some() {
                    self.pressed(win, m.point());
                } else if self.inside(p) {
                    let hit = self.hit(p);
                    self.with(win, |g, cx| g.double_click(cx, hit));
                }
            }
            WM_CAPTURECHANGED => {
                self.shared.guides.borrow_mut().hide();
                if matches!(
                    self.press.take(),
                    Some(
                        Press::Move { moved: true, .. }
                            | Press::Resize { .. }
                            | Press::Scale { .. }
                    )
                ) {
                    self.settle(win);
                    self.keep_place(win);
                }
            }
            WM_RBUTTONUP => {
                let (x, y) = m.point();
                if self.shared.editing.get() && !self.gadget.controls(&self.item.opts).is_empty() {
                    self.open_options(win);
                    return Some(0);
                }
                let entries = self.whole_menu();
                self.open_menu(win, entries, win.client_to_screen(x, y));
            }
            menu::PICKED => self.picked(win, m.wparam),
            WM_MOUSEWHEEL => {
                let n = m.wheel_delta() as f32 / 120.0;
                self.with(win, |g, cx| g.wheel(cx, n));
            }
            WM_SETCURSOR => {
                // Only the client area is ours (HTCLIENT).
                if m.lparam & 0xFFFF != HTCLIENT {
                    return None;
                }
                let at = monitor::cursor().map(|(x, y)| win.screen_to_client(x, y));
                let p = at.map(|at| self.point(win, at));
                if self.shared.editing.get() {
                    set_pointer(match p.and_then(|p| self.corner(p)) {
                        Some((right, bottom)) if right == bottom => Pointer::Corner,
                        Some(_) => Pointer::OtherCorner,
                        None => Pointer::Move,
                    });
                    return Some(1);
                }
                set_pointer(match p {
                    Some(p) if self.inside(p) => self.gadget.pointer(p.0, p.1),
                    _ => Pointer::Arrow,
                });
                return Some(1);
            }
            WM_KEYDOWN => {
                return self.with(win, |g, cx| g.key(cx, m.vkey())).then_some(0);
            }
            WM_CHAR => self.with(win, |g, cx| g.char(cx, m.wparam as u16)),
            WM_ACTIVATE => {
                // One that is written on comes in front, and goes back afterwards.
                self.raise(win, (m.wparam & 0xFFFF) as u32 != WA_INACTIVE);
                return None;
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.set_focus(win, m.id == WM_SETFOCUS);
                return None;
            }
            WM_DPICHANGED => {
                if self.press.is_none() {
                    self.go_back(win);
                }
            }
            WM_DISPLAYCHANGE => self.go_back(win),
            WM_SETTINGCHANGE if m.wparam == WORK_AREA => self.go_back(win),
            WM_TIMECHANGE => self.with(win, |g, cx| g.wake(cx)),
            WM_POWERBROADCAST => {
                if m.wparam == PBT_APMRESUMEAUTOMATIC as usize {
                    self.with(win, |g, cx| g.wake(cx));
                }
                return None;
            }
            WM_DEVICECHANGE => {
                if DRIVES.contains(&m.wparam) {
                    self.with(win, |g, cx| g.wake(cx));
                }
                return None;
            }
            WM_ENDSESSION => {
                self.with(win, |g, cx| g.focus(cx, false));
            }
            // Alt+F4 on a note, and programs that close every window: the gadget stays.
            WM_CLOSE => {}
            WM_DESTROY => {
                // What was written last is kept.
                self.with(win, |g, cx| g.focus(cx, false));
                self.shared.bodies.borrow_mut().remove(&self.id);
                self.shared.paused.borrow_mut().remove(&self.id);
                self.shared.live.forget(self.id);
                self.surface = None;
            }
            id if (TOLD..TOLD_END).contains(&id) => self.with(win, |g, cx| g.told(cx, id)),
            _ => return None,
        }
        Some(0)
    }
}
