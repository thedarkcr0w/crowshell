//! Editing the layout: all gadgets come to the front, are moved anywhere and made larger or
//! smaller by their corners ([`crate::frame`]); lines show what one is in line with, and a
//! small bar says that this is going on and ends it.

use std::rc::Rc;

use crow_render::{LayeredSurface, Rect};
use crow_theme::{ACCENT, MENU, MUTED, TEXT};
use crow_win32::msg::*;
use crow_win32::{
    Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
};

use crate::gadget::{Kit, Type, white};
use crate::host::{self, Shared};

const GUIDE_CLASS: &str = "CrowShell.GadgetGuide";
const BAR_CLASS: &str = "CrowShell.GadgetBar";

/// The sizes of the grid, in pixels at 100 %.
pub const GRID: i32 = 16;

struct Still;

impl WindowHandler for Still {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        (m.id == WM_PAINT).then(|| {
            win.paint(|| ());
            0
        })
    }
}

fn options(title: &str, kind: WindowKind) -> WindowOptions {
    WindowOptions {
        title: title.into(),
        kind,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    }
}

struct Guide {
    surface: Option<LayeredSurface>,
    at: Option<PxRect>,
    window: Window,
}

impl Guide {
    fn new(class: &WindowClass) -> crow_win32::Result<Self> {
        Ok(Self {
            window: Window::create(
                class,
                &options("Guide", WindowKind::Overlay),
                Box::new(Still),
            )?,
            surface: None,
            at: None,
        })
    }

    fn show(&mut self, kit: &Kit, at: Option<PxRect>) {
        let win = self.window.win();
        if at == self.at {
            return;
        }
        self.at = at;
        let Some(r) = at else {
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            return;
        };
        let s = self.surface.get_or_insert_with(|| LayeredSurface::new(win));
        let drawn = s.draw(&kit.r, r, 96, |c| {
            let (w, h) = c.size();
            c.fill_rect(Rect::new(0.0, 0.0, w, h), ACCENT.with_alpha(0.9));
        });
        match drawn {
            Ok(_) => win.set_visible(true),
            Err(e) => eprintln!("guide: {e}"),
        }
    }
}

/// The lines a gadget that is moved keeps to.
#[derive(Default)]
pub struct Guides(Option<(Guide, Guide, WindowClass)>);

impl Guides {
    /// At `x` and at `y`, across a display.
    pub fn show(&mut self, kit: &Kit, x: Option<i32>, y: Option<i32>, screen: PxRect) {
        if self.0.is_none() {
            if x.is_none() && y.is_none() {
                return;
            }
            let made = WindowClass::register(GUIDE_CLASS)
                .and_then(|c| Ok((Guide::new(&c)?, Guide::new(&c)?, c)));
            match made {
                Ok(m) => self.0 = Some(m),
                Err(e) => return eprintln!("guides: {e}"),
            }
        }
        let Some((a, b, _)) = &mut self.0 else { return };
        a.show(
            kit,
            x.map(|x| PxRect {
                left: x,
                right: x + 1,
                ..screen
            }),
        );
        b.show(
            kit,
            y.map(|y| PxRect {
                top: y,
                bottom: y + 1,
                ..screen
            }),
        );
    }

    pub fn hide(&mut self) {
        // Their windows go, too: they are not needed often.
        self.0 = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Grid,
    Lock,
    Add,
    Done,
}

/// The bar's buttons and their places, in DIPs.
fn buttons() -> [(Id, &'static str, Rect); 4] {
    let mut x = 124.0;
    [
        (Id::Grid, "Grid", 64.0),
        (Id::Lock, "Lock all", 84.0),
        (Id::Add, "Add", 60.0),
        (Id::Done, "Done", 72.0),
    ]
    .map(|(id, name, w)| {
        let r = Rect::new(x, 8.0, w, 32.0);
        x += w + 6.0;
        (id, name, r)
    })
}

pub const BAR: (f32, f32) = (434.0, 48.0);
const EDGE: f32 = 24.0;

pub fn draw_bar(
    c: &mut crow_render::Canvas<'_>,
    kit: &Kit,
    hot: Option<Id>,
    grid: bool,
    locked: bool,
) {
    let r = Rect::new(0.0, 0.0, BAR.0, BAR.1);
    c.shadow(r, 16.0, 4.0, 18.0, crow_theme::SHADOW);
    c.panel(r, 16.0, MENU);
    c.stroke_round_rect(r.inset(0.5, 0.5), 15.5, crow_theme::BORDER, 1.0);
    let t = Type::text(13.0).semibold();
    kit.text(c, "Edit layout", t, Rect::new(18.0, 0.0, 104.0, 48.0), TEXT);
    for (id, name, r) in buttons() {
        let on = match id {
            Id::Grid => grid,
            Id::Lock => locked,
            Id::Done => true,
            Id::Add => false,
        };
        let hot = hot == Some(id);
        let back = match (on, hot) {
            (true, true) => ACCENT,
            (true, false) => ACCENT.with_alpha(0.78),
            (false, true) => white(0.15),
            (false, false) => white(0.08),
        };
        c.fill_round_rect(r, 9.0, back);
        let t = Type::text(12.5).semibold().center();
        kit.text(c, name, t, r, if on || hot { TEXT } else { MUTED });
    }
}

/// The bar.
pub struct Bar {
    shared: Rc<Shared>,
    surface: Option<LayeredSurface>,
    hot: Option<Id>,
    tracking: bool,
}

impl Bar {
    /// Opens it at the top of the main display.
    pub fn open(shared: Rc<Shared>) -> crow_win32::Result<(Window, WindowClass)> {
        let class = WindowClass::register(BAR_CLASS)?;
        let bar = Bar {
            shared: shared.clone(),
            surface: None,
            hot: None,
            tracking: false,
        };
        let opts = options("Edit layout", WindowKind::LayeredPopup);
        let window = Window::create(&class, &opts, Box::new(bar))?;
        window.win().post(SHOW, 0, 0);
        Ok((window, class))
    }

    fn render(&mut self, win: Win) {
        let screens = crate::place::screens();
        let Some(s) = screens.first() else { return };
        let mid = (s.work.left + s.work.right) / 2;
        let d = win.dpi();
        let (w, h) = (
            dpi::to_px(BAR.0 + 2.0 * EDGE, d),
            dpi::to_px(BAR.1 + 2.0 * EDGE, d),
        );
        let top = s.work.top + dpi::to_px(4.0, d);
        let rect = PxRect {
            left: mid - w / 2,
            top,
            right: mid - w / 2 + w,
            bottom: top + h,
        };
        let (grid, locked) = (self.shared.grid() > 1, self.shared.locked());
        let hot = self.hot;
        let kit = &self.shared.kit;
        let surface = self.surface.get_or_insert_with(|| LayeredSurface::new(win));
        let r = surface.draw(&kit.r, rect, d, |c| {
            c.set_origin(EDGE, EDGE);
            draw_bar(c, kit, hot, grid, locked);
            c.set_origin(0.0, 0.0);
        });
        if let Err(e) = r {
            eprintln!("bar: {e}");
        }
    }

    fn at(win: Win, (x, y): (i32, i32)) -> Option<Id> {
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d) - EDGE, dpi::to_dips(y, d) - EDGE);
        let all = buttons();
        let hit = all.iter().find(|(_, _, r)| r.contains(x, y));
        hit.map(|(id, ..)| *id)
    }
}

const SHOW: u32 = WM_APP + 1;

impl WindowHandler for Bar {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let tell = |msg| {
            if let Some(h) = self.shared.host.get() {
                h.post(msg, 0, 0);
            }
        };
        match m.id {
            SHOW => {
                // Twice, if the first time brings it to a display with another scale.
                self.render(win);
                self.render(win);
                if !self.shared.hidden {
                    win.show_and_activate();
                }
            }
            WM_PAINT => win.paint(|| ()),
            WM_ERASEBKGND => return Some(1),
            WM_MOUSEMOVE => {
                if !self.tracking {
                    self.tracking = true;
                    win.track_mouse_leave();
                }
                let hot = Self::at(win, m.point());
                if hot != self.hot {
                    self.hot = hot;
                    self.render(win);
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hot.take().is_some() {
                    self.render(win);
                }
            }
            WM_LBUTTONUP => match Self::at(win, m.point()) {
                Some(Id::Grid) => {
                    let grid = if self.shared.grid() > 1 { 0 } else { GRID };
                    self.shared.set_desktop("grid", &grid.to_string());
                    self.render(win);
                }
                Some(Id::Lock) => {
                    let on = !self.shared.locked();
                    self.shared
                        .set_desktop("lock", if on { "yes" } else { "no" });
                    self.render(win);
                }
                Some(Id::Add) => crate::gallery::launch(),
                Some(Id::Done) => tell(host::EDIT_END),
                None => {}
            },
            WM_KEYDOWN if m.vkey() == VK_ESCAPE.0 || m.vkey() == VK_RETURN.0 => {
                tell(host::EDIT_END);
            }
            WM_CLOSE => tell(host::EDIT_END),
            _ => return None,
        }
        Some(0)
    }
}
