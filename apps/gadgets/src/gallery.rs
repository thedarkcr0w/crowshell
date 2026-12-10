//! The gallery: every gadget there is, to add by double-clicking or by dragging it to the
//! desktop. A process of its own, so that what it needs is gone when it closes; it tells the
//! one that hosts the gadgets.

use crow_render::{Backend, Canvas, Color, LayeredSurface, Rect, Surface};
use crow_theme::window::{BASE_OPAQUE, BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, MUTED, TEXT};
use crow_ui::caption::Caption;
use crow_win32::msg::*;
use crow_win32::{
    Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi, monitor,
};

use crate::gadget::{Gadget, Kind, Kit, Look, Type};
use crate::host;
use crate::sidebar;
use crate::store::Opts;

const CLASS: &str = "CrowShell.Gallery";
const GHOST_CLASS: &str = "CrowShell.GalleryDrag";

pub const SIZE: (f32, f32) = (820.0, 704.0);
const BAR: f32 = 48.0;
const PAD: f32 = 24.0;
const GAP: f32 = 12.0;
const GRID_Y: f32 = 138.0;
/// The kinds to choose from, above the grid.
const CHIPS_Y: f32 = 94.0;
const CHIP_H: f32 = 30.0;
const FOOT: f32 = 68.0;
const TILE_W: f32 = 178.0;
const TILE_H: f32 = 164.0;
const NAME_H: f32 = 30.0;

pub struct Gallery {
    kit: Kit,
    caption: Caption,
    surface: Option<Surface>,
    opaque: bool,
    samples: Vec<(Offer, Box<dyn Gadget>)>,
    query: String,
    /// The kinds there are ([`Kind::group`]), and which is shown; all of them at first.
    groups: Vec<&'static str>,
    group: Option<usize>,
    /// Which of those shown.
    selected: usize,
    hover: Option<Hit>,
    scroll: f32,
    /// The tile the button went down on, and where (screen pixels).
    press: Option<(usize, (i32, i32))>,
    ghost: Option<Ghost>,
    ghost_class: Option<WindowClass>,
    /// What was added last.
    said: Option<String>,
    tracking: bool,
}

/// What can be added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Offer {
    One(Kind),
    /// Several at once, at the edge of the display.
    Sidebar,
}

impl Offer {
    fn name(self) -> &'static str {
        match self {
            Offer::One(k) => k.name(),
            Offer::Sidebar => "Sidebar",
        }
    }

    fn group(self) -> &'static str {
        match self {
            Offer::One(k) => k.group(),
            Offer::Sidebar => Kind::Cpu.group(),
        }
    }

    fn about(self) -> &'static str {
        match self {
            Offer::One(k) => k.about(),
            Offer::Sidebar => "The PC's meters, one below the other at the edge of the display.",
        }
    }

    fn add(self, at: Option<(i32, i32)>) {
        match self {
            Offer::One(k) => host::add(k, at),
            Offer::Sidebar => host::add_sidebar(at),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Tile(usize),
    Add,
    /// A kind, or all of them.
    Chip(Option<usize>),
}

/// The gadget under the mouse while it is dragged.
struct Ghost {
    window: Window,
    size: (i32, i32),
}

struct GhostWindow;

impl WindowHandler for GhostWindow {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        (m.id == WM_PAINT).then(|| {
            win.paint(|| ());
            0
        })
    }
}

impl Ghost {
    fn new(
        kit: &Kit,
        class: &WindowClass,
        g: &dyn Gadget,
        dpi_of: Win,
    ) -> crow_win32::Result<Self> {
        let opts = WindowOptions {
            title: "Gadget".into(),
            kind: WindowKind::Overlay,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(class, &opts, Box::new(GhostWindow))?;
        const EDGE: f32 = 16.0;
        let d = dpi_of.dpi();
        let (w, h) = g.size();
        let size = (dpi::to_px(w + 2.0 * EDGE, d), dpi::to_px(h + 2.0 * EDGE, d));
        let mut s = LayeredSurface::new(window.win());
        s.set_presentation(220, 0);
        let rect = crate::place::rect_at((-30_000, -30_000), size);
        s.draw(&kit.r, rect, d, |c| {
            c.set_origin(EDGE, EDGE);
            g.draw(c, kit, Look::default());
            c.set_origin(0.0, 0.0);
        })?;
        Ok(Self { window, size })
    }

    fn follow(&self, (x, y): (i32, i32)) {
        let (l, t) = (x - self.size.0 / 2, y - self.size.1 / 2);
        let w = self.window.win();
        w.set_rect_px(l, t, l + self.size.0, t + self.size.1);
        w.set_visible(true);
    }
}

/// The text of the kinds.
fn chip() -> Type {
    Type::text(12.5)
}

impl Gallery {
    pub fn new() -> crow_render::Result<Self> {
        let kit = Kit::new()?;
        let mut samples: Vec<(Offer, Box<dyn Gadget>)> = Kind::ALL
            .into_iter()
            .map(|k| (Offer::One(k), k.sample(&kit, &Opts::default())))
            .collect();
        samples.push((Offer::Sidebar, Box::new(sidebar::Preview::new(&kit))));
        let mut groups = Vec::new();
        for (k, _) in &samples {
            if !groups.contains(&k.group()) {
                groups.push(k.group());
            }
        }
        Ok(Self {
            caption: Caption::new(&kit.r, BAR)?,
            kit,
            surface: None,
            opaque: true,
            samples,
            query: String::new(),
            groups,
            group: None,
            selected: 0,
            hover: None,
            scroll: 0.0,
            press: None,
            ghost: None,
            ghost_class: None,
            said: None,
            tracking: false,
        })
    }

    /// Shows those of one kind ([`Kind::group`]), `scroll` DIPs down.
    pub fn show(&mut self, group: &str, scroll: f32) {
        self.group = self.groups.iter().position(|g| *g == group);
        self.scroll = scroll;
        self.keep_scroll(SIZE);
    }

    /// The gadgets that match what was typed, as places in `samples`.
    fn shown(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        (0..self.samples.len())
            .filter(|i| {
                let k = self.samples[*i].0;
                // What is typed is looked for among all of them.
                if q.is_empty() {
                    return self.group.is_none_or(|g| self.groups[g] == k.group());
                }
                k.name().to_lowercase().contains(&q) || k.about().to_lowercase().contains(&q)
            })
            .collect()
    }

    fn columns(size: (f32, f32)) -> usize {
        (((size.0 - 2.0 * PAD + GAP) / (TILE_W + GAP)) as usize).max(1)
    }

    fn grid(size: (f32, f32)) -> Rect {
        Rect::new(
            0.0,
            GRID_Y - 4.0,
            size.0,
            (size.1 - GRID_Y - FOOT).max(0.0) + 4.0,
        )
    }

    fn tiles(&self, size: (f32, f32)) -> Vec<(usize, Rect)> {
        let n = Self::columns(size);
        // What is left over goes between them.
        let w = (size.0 - 2.0 * PAD - GAP * (n as f32 - 1.0)) / n as f32;
        self.shown()
            .into_iter()
            .enumerate()
            .map(|(at, i)| {
                let x = PAD + (at % n) as f32 * (w + GAP);
                let y = GRID_Y + (at / n) as f32 * (TILE_H + GAP) - self.scroll;
                (i, Rect::new(x, y, w, TILE_H))
            })
            .collect()
    }

    /// What to choose a kind by.
    fn chips(&self) -> Vec<(Option<usize>, &'static str, Rect)> {
        let mut x = PAD;
        let names = self.groups.iter().enumerate();
        core::iter::once((None, "All"))
            .chain(names.map(|(i, n)| (Some(i), *n)))
            .map(|(i, name)| {
                let w = self.kit.measure(name, chip()) + 28.0;
                let r = Rect::new(x, CHIPS_Y, w, CHIP_H);
                x += w + 8.0;
                (i, name, r)
            })
            .collect()
    }

    fn add_button(size: (f32, f32)) -> Rect {
        Rect::new(size.0 - PAD - 108.0, size.1 - FOOT + 18.0, 108.0, 34.0)
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if Self::add_button(size).contains(x, y) {
            return Some(Hit::Add);
        }
        if let Some((i, ..)) = self.chips().iter().find(|(.., r)| r.contains(x, y)) {
            return Some(Hit::Chip(*i));
        }
        if !Self::grid(size).contains(x, y) {
            return None;
        }
        self.tiles(size)
            .iter()
            .position(|(_, r)| r.contains(x, y))
            .map(Hit::Tile)
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let size = c.size();
        let (w, h) = size;
        let kit = &self.kit;
        c.clear(Color::TRANSPARENT);
        let base = if self.opaque {
            BASE_OPAQUE
        } else {
            crow_theme::window::base()
        };
        c.fill_rect(Rect::new(0.0, 0.0, w, h), base);
        crow_ui::glass::sheen(c);
        let t = Type::display(22.0).semibold();
        kit.text(c, "Gadgets", t, Rect::new(PAD, 12.0, 300.0, 34.0), TEXT);
        let at = Rect::new(PAD, 52.0, w - 2.0 * PAD - 260.0, 30.0);
        let help = "Double-click a gadget, or drag it to the desktop.";
        kit.text(c, help, Type::text(13.0), at, MUTED);
        // Search.
        let f = Rect::new(w - PAD - 240.0, 50.0, 240.0, 34.0);
        c.fill_round_rect(f, 9.0, CARD);
        c.stroke_round_rect(f.inset(0.5, 0.5), 8.5, BORDER, 1.0);
        let icon = Rect::new(f.x + 6.0, f.y, 26.0, f.h);
        kit.text(c, "\u{E721}", Type::glyph(13.0), icon, MUTED);
        let tr = Rect::new(f.x + 36.0, f.y, f.w - 46.0, f.h);
        let t = Type::text(13.0);
        if self.query.is_empty() {
            kit.text(c, "Search gadgets", t, tr, FAINT);
        } else {
            kit.text(c, &self.query, t, tr, TEXT);
            let x = kit.measure(&self.query, t).min(tr.w);
            c.fill_rect(Rect::new(tr.x + x + 1.0, f.y + 9.0, 1.5, 16.0), ACCENT);
        }
        for (i, name, r) in self.chips() {
            let on = self.group == i && self.query.trim().is_empty();
            let back = match on {
                true => SELECTED,
                false if self.hover == Some(Hit::Chip(i)) => CARD_HOVER,
                false => CARD,
            };
            c.fill_round_rect(r, CHIP_H / 2.0, back);
            c.stroke_round_rect(r.inset(0.5, 0.5), CHIP_H / 2.0 - 0.5, BORDER, 1.0);
            kit.text(c, name, chip().center(), r, if on { TEXT } else { MUTED });
        }
        let tiles = self.tiles(size);
        c.clip(Self::grid(size), |c| {
            for (at, (i, r)) in tiles.iter().enumerate() {
                if r.bottom() > GRID_Y - 4.0 && r.y < h - FOOT {
                    self.draw_tile(c, at, *i, *r);
                }
            }
        });
        c.set_origin(0.0, 0.0);
        if tiles.is_empty() {
            let at = Rect::new(PAD, GRID_Y + 60.0, w - 2.0 * PAD, 30.0);
            let t = Type::text(14.0).center();
            kit.text(c, "No gadget like that", t, at, MUTED);
        }
        self.draw_foot(c, size, tiles.get(self.selected).map(|(i, _)| *i));
    }

    fn draw_tile(&self, c: &mut Canvas<'_>, at: usize, i: usize, r: Rect) {
        let (kind, g) = &self.samples[i];
        let back = if at == self.selected {
            SELECTED
        } else if self.hover == Some(Hit::Tile(at)) {
            CARD_HOVER
        } else {
            CARD
        };
        c.fill_round_rect(r, 12.0, back);
        c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        let (gw, gh) = g.size();
        let s = ((r.w - 28.0) / gw).min((r.h - NAME_H - 24.0) / gh).min(1.0);
        let x = r.x + (r.w - gw * s) / 2.0;
        let y = r.y + 4.0 + (r.h - NAME_H - gh * s) / 2.0;
        c.set_origin(x, y);
        c.scaled((0.0, 0.0), (s, s), |c| {
            g.draw(c, &self.kit, Look::default())
        });
        c.set_origin(0.0, 0.0);
        let at = Rect::new(r.x + 6.0, r.bottom() - NAME_H, r.w - 12.0, NAME_H - 6.0);
        let t = Type::text(12.5).semibold().center();
        self.kit.text(c, kind.name(), t, at, TEXT);
    }

    fn draw_foot(&self, c: &mut Canvas<'_>, size: (f32, f32), i: Option<usize>) {
        let (w, h) = size;
        let foot = Rect::new(0.0, h - FOOT, w, FOOT);
        c.fill_rect(foot, Color::rgba(0, 0, 0, 0.14));
        c.fill_rect(Rect::new(0.0, foot.y, w, 1.0), BORDER);
        let Some(i) = i else { return };
        let kind = self.samples[i].0;
        let t = Type::text(14.0).semibold();
        let room = w - 2.0 * PAD - 130.0;
        let at = Rect::new(PAD, foot.y + 12.0, room, 22.0);
        self.kit.text(c, kind.name(), t, at, TEXT);
        let about = self.said.as_deref().unwrap_or(kind.about());
        let at = Rect::new(PAD, foot.y + 33.0, room, 20.0);
        self.kit.text(c, about, Type::text(12.5), at, MUTED);
        let b = Self::add_button(size);
        let lit = if self.hover == Some(Hit::Add) {
            1.0
        } else {
            0.88
        };
        c.fill_round_rect(b, 8.0, ACCENT.with_alpha(lit));
        let t = Type::text(13.0).semibold().center();
        self.kit.text(c, "Add", t, b, TEXT);
    }

    fn size(win: Win) -> (f32, f32) {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    fn select(&mut self, win: Win, at: usize) {
        let n = self.shown().len();
        self.selected = at.min(n.saturating_sub(1));
        self.said = None;
        // In view.
        let size = Self::size(win);
        let grid = Self::grid(size);
        if let Some((_, r)) = self.tiles(size).get(self.selected) {
            if r.y < grid.y + 4.0 {
                self.scroll -= grid.y + 4.0 - r.y;
            } else if r.bottom() > grid.bottom() {
                self.scroll += r.bottom() - grid.bottom();
            }
        }
        self.keep_scroll(size);
        win.invalidate();
    }

    fn keep_scroll(&mut self, size: (f32, f32)) {
        let rows = self.shown().len().div_ceil(Self::columns(size)) as f32;
        let all = rows * (TILE_H + GAP) - GAP + 8.0;
        let most = (all - Self::grid(size).h + 4.0).max(0.0);
        self.scroll = self.scroll.clamp(0.0, most);
    }

    fn add(&mut self, win: Win, at: usize, place: Option<(i32, i32)>) {
        let Some(kind) = self.shown().get(at).map(|i| self.samples[*i].0) else {
            return;
        };
        kind.add(place);
        self.said = Some("It is on the desktop.".into());
        win.invalidate();
    }

    fn mouse_moved(&mut self, win: Win, m: &Msg) {
        if let Some((at, from)) = self.press {
            let Some(now) = monitor::cursor() else { return };
            let far = (now.0 - from.0).abs().max((now.1 - from.1).abs()) > 6;
            if self.ghost.is_none()
                && far
                && let Some(i) = self.shown().get(at)
            {
                if self.ghost_class.is_none() {
                    self.ghost_class = WindowClass::register(GHOST_CLASS).ok();
                }
                let Some(class) = &self.ghost_class else {
                    return;
                };
                self.ghost = Ghost::new(&self.kit, class, &*self.samples[*i].1, win)
                    .inspect_err(|e| eprintln!("drag picture: {e}"))
                    .ok();
            }
            if let Some(g) = &self.ghost {
                g.follow(now);
            }
            return;
        }
        if !self.tracking {
            self.tracking = true;
            win.track_mouse_leave();
        }
        let (x, y) = Self::point(win, m);
        let hover = self.hit(Self::size(win), x, y);
        if hover != self.hover {
            self.hover = hover;
            win.invalidate();
        }
    }

    fn key(&mut self, win: Win, vk: u16) -> bool {
        let n = Self::columns(Self::size(win));
        match vk {
            v if v == VK_LEFT.0 => self.select(win, self.selected.saturating_sub(1)),
            v if v == VK_RIGHT.0 => self.select(win, self.selected + 1),
            v if v == VK_UP.0 => self.select(win, self.selected.saturating_sub(n)),
            v if v == VK_DOWN.0 => self.select(win, self.selected + n),
            v if v == VK_RETURN.0 => self.add(win, self.selected, None),
            v if v == VK_BACK.0 => {
                self.query.pop();
                self.select(win, 0);
            }
            v if v == VK_ESCAPE.0 => {
                if self.query.is_empty() {
                    win.close();
                } else {
                    self.query.clear();
                    self.select(win, 0);
                }
            }
            _ => return false,
        }
        true
    }
}

impl WindowHandler for Gallery {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if let Some(r) = self.caption.on_message(win, &m, |_, _| false) {
            return Some(r);
        }
        match m.id {
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.opaque = !crow_ui::glass::dress(win);
                win.invalidate();
            }
            WM_CREATE => {
                if let Err(e) = crow_win32::dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                self.opaque = !crow_ui::glass::dress(win);
                self.surface = Some(Surface::new(win, Backend::Software));
            }
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => {
                let Some(mut s) = self.surface.take() else {
                    win.paint(|| ());
                    return Some(0);
                };
                let r = win.paint(|| {
                    s.draw(&self.kit.r, |c| {
                        self.draw(c);
                        self.caption.draw(c, win);
                    })
                });
                self.surface = Some(s);
                match r {
                    Ok(crow_render::Frame::DeviceLost) => win.invalidate(),
                    Ok(_) => {}
                    Err(e) => eprintln!("gallery draw failed: {e}"),
                }
            }
            WM_SIZE => {
                self.keep_scroll(Self::size(win));
                win.invalidate();
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
            }
            WM_MOUSEMOVE => self.mouse_moved(win, &m),
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    win.invalidate();
                }
            }
            WM_LBUTTONDOWN => {
                let (x, y) = Self::point(win, &m);
                match self.hit(Self::size(win), x, y) {
                    Some(Hit::Tile(at)) => {
                        self.select(win, at);
                        if let Some(p) = monitor::cursor() {
                            self.press = Some((at, p));
                            win.set_capture();
                        }
                    }
                    Some(Hit::Add) => self.add(win, self.selected, None),
                    Some(Hit::Chip(i)) => {
                        self.group = i;
                        self.query.clear();
                        self.scroll = 0.0;
                        self.select(win, 0);
                    }
                    None => {}
                }
            }
            WM_LBUTTONUP => {
                let press = self.press.take();
                let dragged = self.ghost.take().is_some();
                if press.is_some() {
                    win.release_capture();
                }
                if let (Some((at, _)), true, Some((x, y))) = (press, dragged, monitor::cursor()) {
                    let here = win
                        .hwnd()
                        .rect()
                        .is_some_and(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
                    if !here {
                        self.add(win, at, Some((x, y)));
                    }
                }
            }
            WM_CAPTURECHANGED => {
                self.press = None;
                self.ghost = None;
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = Self::point(win, &m);
                match self.hit(Self::size(win), x, y) {
                    Some(Hit::Tile(at)) => self.add(win, at, None),
                    Some(Hit::Add) => self.add(win, self.selected, None),
                    Some(Hit::Chip(_)) | None => {}
                }
            }
            WM_MOUSEWHEEL => {
                self.scroll -= m.wheel_delta() as f32 / 120.0 * 60.0;
                self.keep_scroll(Self::size(win));
                win.invalidate();
            }
            WM_KEYDOWN => return self.key(win, m.vkey()).then_some(0),
            WM_CHAR => {
                if let Some(ch) = char::from_u32(m.wparam as u32).filter(|c| !c.is_control()) {
                    self.query.push(ch);
                    self.scroll = 0.0;
                    self.select(win, 0);
                }
            }
            WM_DESTROY => {
                host::touch(false);
                post_quit(0);
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Opens the gallery (its own process), from the one that hosts the gadgets.
pub fn launch() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), "--gallery") {
        eprintln!("gallery not opened: {e}");
    }
}

/// Shows the gallery; one that is open comes to the front.
pub fn run() -> crow_win32::Result<()> {
    if let Some(h) = Hwnd::find_by_class(CLASS) {
        h.activate();
        return Ok(());
    }
    let test_area = match monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Gadgets".into(),
        kind: WindowKind::Normal,
        width_dips: SIZE.0,
        height_dips: SIZE.1,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(Gallery::new()?))?;
    host::touch(true);
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None => window.show(),
    }
    run_message_loop();
    drop(window);
    Ok(())
}
