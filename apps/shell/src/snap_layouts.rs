//! The layouts to put a window into, as pictures on glass: [`Flyout`] opens over the window
//! in front with Win+Z (a click, or a number for the layout and one for the part of it; or
//! arrows and Enter), [`Bar`] comes down at the top of the display while a window is dragged
//! there.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::monitor::MonitorRects;
use crow_win32::msg::*;
use crow_win32::{
    Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
};

use crate::arrange::{self, Layout};
use crate::theme::*;

pub const SHOW: u32 = WM_APP + 1;
pub const HIDE: u32 = WM_APP + 2;
/// To the dock: part `wparam & 0xFF` of layout `wparam >> 8` was chosen; it was closed.
pub const PICKED: u32 = WM_APP + 248;
pub const CLOSED: u32 = WM_APP + 249;

const CARD_W: f32 = 128.0;
const CARD_H: f32 = 80.0;
const GAP: f32 = 12.0;
const PAD: f32 = 16.0;
const MARGIN: f32 = 24.0;
const RADIUS: f32 = 18.0;
/// Between the parts of a picture.
const SEAM: f32 = 2.0;
/// How many pictures are beside each other.
const COLUMNS: usize = 4;

/// Where the pictures are, in a window that is as large as [`Grid::size`].
struct Grid {
    n: usize,
    columns: usize,
}

impl Grid {
    fn new(n: usize, columns: usize) -> Self {
        let columns = n.clamp(1, columns);
        Self { n, columns }
    }

    fn panel(&self) -> Rect {
        let (c, r) = (self.columns, self.n.div_ceil(self.columns).max(1));
        let across = |n: usize, size: f32| n as f32 * size + (n - 1) as f32 * GAP + 2.0 * PAD;
        Rect::new(MARGIN, MARGIN, across(c, CARD_W), across(r, CARD_H))
    }

    fn size(&self) -> (f32, f32) {
        let p = self.panel();
        (p.w + 2.0 * MARGIN, p.h + 2.0 * MARGIN)
    }

    fn card(&self, i: usize) -> Rect {
        let (row, col) = (i / self.columns, i % self.columns);
        Rect::new(
            MARGIN + PAD + col as f32 * (CARD_W + GAP),
            MARGIN + PAD + row as f32 * (CARD_H + GAP),
            CARD_W,
            CARD_H,
        )
    }

    fn part(&self, i: usize, p: arrange::Part) -> Rect {
        let c = self.card(i);
        let r = Rect::new(
            c.x + p.x * c.w,
            c.y + p.y * c.h,
            (p.w * c.w).max(8.0),
            (p.h * c.h).max(8.0),
        );
        r.inset(SEAM, SEAM)
    }

    /// The layout and the part of it at a point.
    fn at(&self, layouts: &[Layout], x: f32, y: f32) -> Option<(usize, usize)> {
        let i = (0..self.n).find(|i| self.card(*i).contains(x, y))?;
        // Parts the user drew may lie on each other: the smallest one.
        let parts = layouts[i].iter().enumerate();
        let j = parts
            .filter(|(_, p)| self.part(i, **p).contains(x, y))
            .min_by(|(_, a), (_, b)| (a.w * a.h).total_cmp(&(b.w * b.h)))?
            .0;
        Some((i, j))
    }
}

struct Look {
    digit: TextStyle,
    small: TextStyle,
}

impl Look {
    fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::WEIGHT_SEMIBOLD as S;
        Ok(Self {
            digit: r.text_style(FONT_DISPLAY, 16.0, S, Align::Center)?,
            small: r.text_style(FONT, 11.0, S, Align::Center)?,
        })
    }

    /// `numbers`: every layout has one; the parts of the one that is chosen have.
    fn draw(
        &self,
        c: &mut Canvas<'_>,
        grid: &Grid,
        layouts: &[Layout],
        hot: Option<(usize, usize)>,
        numbers: Option<Option<usize>>,
    ) {
        let p = grid.panel();
        c.shadow(p, RADIUS, 8.0, 24.0, Color::rgba(0, 0, 0, 0.5));
        c.panel(p, RADIUS, MENU);
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        for (i, l) in layouts.iter().enumerate() {
            let chosen = numbers == Some(Some(i));
            for (j, part) in l.iter().enumerate() {
                let r = grid.part(i, *part);
                let fill = match hot == Some((i, j)) {
                    true => ACCENT.with_alpha(0.85),
                    false if chosen => Color::rgba(255, 255, 255, 0.24),
                    false => Color::rgba(255, 255, 255, 0.14),
                };
                c.fill_round_rect(r, 5.0, fill);
                c.stroke_round_rect(r.inset(0.5, 0.5), 4.5, BORDER, 1.0);
                if chosen {
                    let n = utf16(&(j + 1).to_string());
                    c.text(&n, &self.digit, r, TEXT);
                }
            }
            if numbers == Some(None) && i < 9 {
                let r = grid.card(i);
                let badge = Rect::new(r.x + r.w / 2.0 - 10.0, r.y + r.h / 2.0 - 10.0, 20.0, 20.0);
                c.fill_round_rect(badge, 6.0, Color::rgba(20, 20, 24, 0.85));
                c.text(&utf16(&(i + 1).to_string()), &self.small, badge, TEXT);
            }
        }
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The size of a work area in DIPs: what decides which layouts there are.
pub fn dips(work: PxRect, dpi: u32) -> (f32, f32) {
    (
        dpi::to_dips(work.width(), dpi),
        dpi::to_dips(work.height(), dpi),
    )
}

pub struct Request {
    pub layouts: Vec<Layout>,
    pub work: PxRect,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

pub struct Flyout {
    mailbox: Mailbox,
    renderer: Renderer,
    look: Look,
    surface: Option<LayeredSurface>,
    layouts: Vec<Layout>,
    /// The layout whose number was typed.
    chosen: Option<usize>,
    hot: Option<(usize, usize)>,
    rect: Option<PxRect>,
    reply_to: Option<Win>,
    visible: bool,
}

/// The part after `at` (or before it), through all layouts.
fn step(layouts: &[Layout], at: Option<(usize, usize)>, by: isize) -> Option<(usize, usize)> {
    let all: Vec<(usize, usize)> = layouts
        .iter()
        .enumerate()
        .flat_map(|(i, l)| (0..l.len()).map(move |j| (i, j)))
        .collect();
    let n = all.len() as isize;
    if n == 0 {
        return None;
    }
    let now = at.and_then(|a| all.iter().position(|x| *x == a));
    let next = match now {
        Some(i) => (i as isize + by).rem_euclid(n),
        None if by > 0 => 0,
        None => n - 1,
    };
    Some(all[next as usize])
}

impl Flyout {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        Ok(Self {
            look: Look::new(&renderer)?,
            renderer,
            mailbox,
            surface: None,
            layouts: Vec::new(),
            chosen: None,
            hot: None,
            rect: None,
            reply_to: None,
            visible: false,
        })
    }

    fn grid(&self) -> Grid {
        Grid::new(self.layouts.len(), COLUMNS)
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        (self.chosen, self.hot) = (None, None);
        self.layouts = req.layouts;
        self.reply_to = Some(req.reply_to);
        win.go_to_display((req.work.left, req.work.top));
        let d = win.dpi();
        let (w, h) = self.grid().size();
        let (w, h) = (dpi::to_px(w, d), dpi::to_px(h, d));
        let left = (req.work.left + req.work.right - w) / 2;
        self.rect = Some(PxRect {
            left,
            top: req.work.top,
            right: left + w,
            bottom: req.work.top + h,
        });
        self.visible = true;
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("layouts: activation refused");
        }
    }

    fn render(&mut self, win: Win) {
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let grid = self.grid();
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| {
            self.look
                .draw(c, &grid, &self.layouts, self.hot, Some(self.chosen));
        });
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("layouts: {e}");
        }
    }

    fn hide(&mut self, win: Win, tell: bool) {
        if !core::mem::take(&mut self.visible) {
            return;
        }
        win.set_visible(false);
        if let Some(s) = self.surface.take() {
            s.put_away();
        }
        if let Some(to) = self.reply_to.filter(|_| tell) {
            to.post(CLOSED, 0, 0);
        }
    }

    fn pick(&mut self, win: Win, (i, j): (usize, usize)) {
        self.hide(win, false);
        if let Some(to) = self.reply_to {
            to.post(PICKED, i << 8 | j, 0);
        }
    }

    /// A number: of a layout, and then of one of its parts.
    fn number(&mut self, win: Win, n: usize) {
        match self.chosen {
            None => {
                let Some(l) = self.layouts.get(n) else { return };
                if l.len() == 1 {
                    self.pick(win, (n, 0));
                    return;
                }
                self.chosen = Some(n);
                self.hot = None;
                self.render(win);
            }
            Some(i) if n < self.layouts[i].len() => self.pick(win, (i, n)),
            Some(_) => {}
        }
    }

    fn hit(&self, win: Win, m: &Msg) -> Option<(usize, usize)> {
        let (x, y) = m.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        self.grid().at(&self.layouts, x, y)
    }
}

impl WindowHandler for Flyout {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => self.hide(win, true),
            SHOW => self.show(win),
            HIDE => self.hide(win, false),
            WM_PAINT => win.paint(|| ()),
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win, true);
                }
                return None;
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                match k {
                    _ if k == VK_ESCAPE.0 || k == VK_BACK.0 => {
                        if self.chosen.take().is_some() {
                            self.render(win);
                        } else if k == VK_ESCAPE.0 {
                            self.hide(win, true);
                        }
                    }
                    _ if k == VK_RETURN.0 || k == 0x20 => {
                        if let Some(at) = self.hot {
                            self.pick(win, at);
                        }
                    }
                    0x31..=0x39 => self.number(win, usize::from(k - 0x31)),
                    0x61..=0x69 => self.number(win, usize::from(k - 0x61)),
                    _ => {
                        let by = match k {
                            _ if k == VK_TAB.0 && key_down(VK_SHIFT) => -1,
                            _ if k == VK_RIGHT.0 || k == VK_DOWN.0 || k == VK_TAB.0 => 1,
                            _ if k == VK_LEFT.0 || k == VK_UP.0 => -1,
                            _ => return Some(0),
                        };
                        self.hot = step(&self.layouts, self.hot, by);
                        self.render(win);
                    }
                }
            }
            WM_MOUSEMOVE => {
                let hot = self.hit(win, &m);
                if hot != self.hot {
                    self.hot = hot;
                    self.render(win);
                }
            }
            WM_LBUTTONUP => {
                if let Some(at) = self.hit(win, &m) {
                    self.pick(win, at);
                }
            }
            _ => return None,
        }
        Some(0)
    }
}

/// The layouts at the top of a display, while a window is dragged near it.
pub struct Bar {
    window: Window,
    _class: WindowClass,
    renderer: Renderer,
    look: Look,
    surface: LayeredSurface,
    layouts: Vec<Layout>,
    grid: Grid,
    mon: MonitorRects,
    rect: PxRect,
    hot: Option<(usize, usize)>,
}

struct Passive;

impl WindowHandler for Passive {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id == WM_PAINT {
            win.paint(|| ());
            return Some(0);
        }
        None
    }
}

/// As wide as the bar may be: a row of pictures, on displays with few and with many.
const BAR_COLUMNS: usize = 8;

impl Bar {
    /// Whether the pointer is where the bar is to be shown: at the display's top, in the
    /// middle.
    pub fn near((x, y): (i32, i32), m: MonitorRects) -> bool {
        let m = m.monitor;
        let high = (m.height() / 8).max(120);
        let side = m.width() / 6;
        y < m.top + high && x > m.left + side && x < m.right - side
    }

    pub fn new(mon: MonitorRects) -> crow_win32::Result<Self> {
        let class = WindowClass::register("CrowShell.SnapBar")?;
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Overlay,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Passive))?;
        let renderer = Renderer::new()?;
        let d = window.win().dpi();
        let layouts = arrange::layouts(dips(mon.work, d), &[]);
        let grid = Grid::new(layouts.len(), BAR_COLUMNS);
        let (w, h) = grid.size();
        let (w, h) = (dpi::to_px(w, d), dpi::to_px(h, d));
        let left = (mon.work.left + mon.work.right - w) / 2;
        // Its margin, for the shadow, is off the display's top: the glass is right at it.
        let top = mon.work.top - dpi::to_px(MARGIN - 8.0, d);
        let mut bar = Self {
            look: Look::new(&renderer)?,
            surface: LayeredSurface::new(window.win()),
            renderer,
            window,
            _class: class,
            layouts,
            grid,
            mon,
            rect: PxRect {
                left,
                top,
                right: left + w,
                bottom: top + h,
            },
            hot: None,
        };
        bar.render();
        bar.window.win().set_visible(true);
        Ok(bar)
    }

    /// The other parts of the layout the pointer is on.
    pub fn rest(&self) -> Vec<PxRect> {
        let Some((i, j)) = self.hot else {
            return Vec::new();
        };
        let parts = self.layouts[i].iter().enumerate();
        parts
            .filter(|(k, _)| *k != j)
            .map(|(_, p)| p.of(self.mon.work))
            .collect()
    }

    /// Over the card that shows where the window would go.
    pub fn raise(&self) {
        self.window.win().raise_topmost();
    }

    pub fn display(&self) -> PxRect {
        self.mon.monitor
    }

    fn render(&mut self) {
        let d = self.window.win().dpi();
        let r = self.surface.draw(&self.renderer, self.rect, d, |c| {
            self.look.draw(c, &self.grid, &self.layouts, self.hot, None);
        });
        if let Err(e) = r {
            eprintln!("layouts: {e}");
        }
    }

    /// The pointer is at a point of the screen: where the window goes from there.
    pub fn follow(&mut self, (x, y): (i32, i32)) -> Option<PxRect> {
        let d = self.window.win().dpi();
        let (x, y) = (
            dpi::to_dips(x - self.rect.left, d),
            dpi::to_dips(y - self.rect.top, d),
        );
        let hot = self.grid.at(&self.layouts, x, y);
        if hot != self.hot {
            self.hot = hot;
            self.render();
        }
        hot.map(|(i, j)| self.layouts[i][j].of(self.mon.work))
    }
}

/// Renders the flyout for a wide display, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    use crow_config::zones::Place;
    let mut f = Flyout::new(Default::default())?;
    let own: Vec<Place> = [(0, 0, 3000, 10000), (3000, 0, 7000, 6500)]
        .iter()
        .filter_map(|p| Place::new(p.0, p.1, p.2, p.3))
        .collect();
    f.layouts = arrange::layouts((2560.0, 1400.0), &own);
    f.hot = Some((3, 1));
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let grid = f.grid();
    let (w, h) = grid.size();
    let (w, h) = (dpi::to_px(w, d) as u32, dpi::to_px(h, d) as u32);
    f.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        f.look.draw(c, &grid, &f.layouts, f.hot, Some(None));
    })?;
    println!("layouts snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_finds_parts() {
        let l = arrange::layouts((1280.0, 700.0), &[]);
        let g = Grid::new(l.len(), COLUMNS);
        for (i, parts) in l.iter().enumerate() {
            for (j, p) in parts.iter().enumerate() {
                let r = g.part(i, *p);
                let found = g.at(&l, r.x + r.w / 2.0, r.y + r.h / 2.0);
                assert_eq!(found, Some((i, j)));
            }
        }
        assert_eq!(g.at(&l, 1.0, 1.0), None);
        let (w, h) = g.size();
        let last = g.card(l.len() - 1);
        assert!(last.right() < w && last.bottom() < h);
    }

    #[test]
    fn arrows_go_through_all_of_them() {
        let l = arrange::layouts((1280.0, 700.0), &[]);
        assert_eq!(step(&l, None, 1), Some((0, 0)));
        assert_eq!(step(&l, Some((0, 1)), 1), Some((1, 0)));
        let last = (l.len() - 1, l.last().unwrap().len() - 1);
        assert_eq!(step(&l, Some((0, 0)), -1), Some(last));
        assert_eq!(step(&l, Some(last), 1), Some((0, 0)));
        assert_eq!(step(&[], None, 1), None);
    }

    #[test]
    fn the_bar_is_near_the_top() {
        let r = PxRect {
            left: 2560,
            top: 0,
            right: 5120,
            bottom: 1440,
        };
        let m = MonitorRects {
            monitor: r,
            work: r,
        };
        assert!(Bar::near((3800, 20), m));
        assert!(!Bar::near((3800, 500), m) && !Bar::near((2570, 5), m));
    }
}
