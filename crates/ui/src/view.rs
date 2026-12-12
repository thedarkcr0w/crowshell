//! A window around something drawn with [`crate::kit`]: a [`View`] draws itself and answers
//! clicks and keys; [`Host`] is the window (own title bar, the user's backdrop, hovering),
//! [`run`] opens one and [`snapshot`] draws one into a picture.

use std::rc::Rc;

use crow_render::{Backend, Canvas, Color, Frame, Rect, Renderer, Surface};
use crow_theme::window::BASE_OPAQUE;
use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, dpi};

use crate::caption::Caption;
use crate::kit::{Cx, Styles, Ui};

/// What a window shows and does. Everything that happens draws it again.
pub trait View {
    /// What a place in the window is.
    type Id: Copy + PartialEq + 'static;

    /// How high the title bar is: the window is dragged by what is free of it.
    fn bar(&self) -> f32 {
        40.0
    }

    /// The window is there.
    fn start(&mut self, _cx: &Cx<'_>) {}

    fn draw(&mut self, ui: &mut Ui<'_, '_, Self::Id>);

    /// The mouse button went down on `id`; `double` for the second time.
    fn press(&mut self, _id: Option<Self::Id>, _double: bool, _cx: &Cx<'_>) {}

    /// The mouse moved with the button down since [`View::press`].
    fn drag(&mut self, _cx: &Cx<'_>) {}

    /// The button went up again, wherever.
    fn release(&mut self, _cx: &Cx<'_>) {}

    /// A click: the button went down and up on `id`.
    fn click(&mut self, id: Self::Id, cx: &Cx<'_>);

    /// A right click.
    fn menu(&mut self, _id: Option<Self::Id>, _cx: &Cx<'_>) {}

    fn wheel(&mut self, _notches: f32, _cx: &Cx<'_>) {}

    /// A key went down: whether it did something.
    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool;

    /// The same with Alt.
    fn alt_key(&mut self, _vk: u16, _cx: &Cx<'_>) -> bool {
        false
    }

    fn char(&mut self, _c: char, _cx: &Cx<'_>) {}

    /// Any other message; it says itself when to draw again.
    fn message(&mut self, _m: &Msg, _cx: &Cx<'_>) -> Option<isize> {
        None
    }

    /// The window is to be closed: whether it may.
    fn close(&mut self, _cx: &Cx<'_>) -> bool {
        true
    }
}

/// The window around a view. When it is destroyed, the thread's message loop ends.
pub struct Host<V: View> {
    view: V,
    renderer: Rc<Renderer>,
    st: Rc<Styles>,
    caption: Caption,
    surface: Option<Surface>,
    hits: Vec<(Rect, V::Id)>,
    hover: Option<V::Id>,
    /// What the button went down on, while it is down.
    pressed: Option<Option<V::Id>>,
    at: (f32, f32),
    tracking: bool,
    opaque: bool,
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
}

impl<V: View> Host<V> {
    pub fn new(view: V) -> crow_render::Result<Self> {
        let renderer = Rc::new(Renderer::new()?);
        Ok(Self {
            st: Rc::new(Styles::new(&renderer)?),
            caption: Caption::new(&renderer, view.bar())?,
            renderer,
            view,
            surface: None,
            hits: Vec::new(),
            hover: None,
            pressed: None,
            at: (-1.0, -1.0),
            tracking: false,
            opaque: false,
            halves: Halves::default(),
        })
    }

    fn find(&self) -> Option<V::Id> {
        let (x, y) = self.at;
        let mut hits = self.hits.iter().rev();
        hits.find(|(r, _)| r.contains(x, y)).map(|(_, id)| *id)
    }

    fn ask<R>(&mut self, win: Win, f: impl FnOnce(&mut V, &Cx<'_>) -> R) -> R {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        let cx = Cx {
            win: Some(win),
            r: &self.renderer,
            st: &self.st,
            at: self.at,
            size: (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d)),
        };
        f(&mut self.view, &cx)
    }

    fn with<R>(&mut self, win: Win, f: impl FnOnce(&mut V, &Cx<'_>) -> R) -> R {
        let out = self.ask(win, f);
        win.invalidate();
        out
    }

    fn draw(&mut self, c: &mut Canvas<'_>) {
        let (w, h) = c.size();
        c.clear(Color::TRANSPARENT);
        let base = if self.opaque {
            BASE_OPAQUE
        } else {
            crow_theme::window::base()
        };
        c.fill_rect(Rect::new(0.0, 0.0, w, h), base);
        crate::glass::sheen(c);
        self.hits.clear();
        let mut ui = Ui::new(c, &self.renderer, &self.st, self.hover, &mut self.hits);
        self.view.draw(&mut ui);
    }

    fn paint(&mut self, win: Win) {
        let Some(mut surface) = self.surface.take() else {
            win.paint(|| ());
            return;
        };
        let renderer = self.renderer.clone();
        let drawn = win.paint(|| {
            surface.draw(&renderer, |c| {
                self.draw(c);
                self.caption.draw(c, win);
            })
        });
        self.surface = Some(surface);
        match drawn {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn mouse_at(&mut self, win: Win, (x, y): (i32, i32)) {
        let d = win.dpi();
        self.at = (dpi::to_dips(x, d), dpi::to_dips(y, d));
    }
}

impl<V: View> WindowHandler for Host<V> {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        let hits = &self.hits;
        let control = |x: f32, y: f32| hits.iter().any(|(r, _)| r.contains(x, y));
        if let Some(r) = self.caption.on_message(win, &m, control) {
            return Some(r);
        }
        match m.id {
            id if id == crate::glass::changed() && id != 0 => {
                self.opaque = !crate::glass::dress(win);
                win.invalidate();
            }
            WM_CREATE => {
                if let Err(e) = crow_win32::dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                self.opaque = !crate::glass::dress(win);
                self.surface = Some(Surface::new(win, Backend::Software));
                self.with(win, |v, cx| v.start(cx));
            }
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => self.paint(win),
            WM_SIZE if m.wparam == msg::SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
            }
            WM_SIZE => win.invalidate(),
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                self.mouse_at(win, m.point());
                if m.wparam & 1 != 0 && self.pressed.is_some() {
                    self.with(win, |v, cx| v.drag(cx));
                } else {
                    let hover = self.find();
                    if hover != self.hover {
                        self.hover = hover;
                        win.invalidate();
                    }
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    win.invalidate();
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.mouse_at(win, m.point());
                let id = self.find();
                self.pressed = Some(id);
                win.set_capture();
                let double = m.id == WM_LBUTTONDBLCLK;
                self.with(win, |v, cx| v.press(id, double, cx));
            }
            WM_LBUTTONUP => {
                self.mouse_at(win, m.point());
                let pressed = self.pressed.take();
                win.release_capture();
                self.hover = self.find();
                let id = self.hover;
                self.with(win, |v, cx| v.release(cx));
                if let Some(id) = id
                    && pressed == Some(Some(id))
                {
                    self.with(win, |v, cx| v.click(id, cx));
                }
            }
            WM_RBUTTONUP => {
                self.mouse_at(win, m.point());
                let id = self.find();
                self.with(win, |v, cx| v.menu(id, cx));
            }
            WM_MOUSEWHEEL => {
                // The wheel's point is in screen pixels.
                let (x, y) = m.point();
                self.mouse_at(win, win.screen_to_client(x, y));
                let notches = m.wheel_delta() as f32 / 120.0;
                self.with(win, |v, cx| v.wheel(notches, cx));
                self.hover = self.find();
            }
            WM_KEYDOWN => {
                let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
                let vk = m.vkey();
                let used = self.with(win, |v, cx| v.key(vk, ctrl, shift, cx));
                return used.then_some(0);
            }
            WM_SYSKEYDOWN => {
                let vk = m.vkey();
                return self.with(win, |v, cx| v.alt_key(vk, cx)).then_some(0);
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(m.wparam as u32) {
                    self.with(win, |v, cx| v.char(c, cx));
                }
            }
            WM_CLOSE => return (!self.with(win, |v, cx| v.close(cx))).then_some(0),
            WM_DESTROY => msg::post_quit(0),
            _ => return self.ask(win, |v, cx| v.message(&m, cx)),
        }
        Some(0)
    }
}

/// Opens a window on a view and runs it until it is closed. With
/// `CROWSHELL_TEST_MONITOR=secondary` on the other display, without taking the focus.
pub fn run<V: View + 'static>(
    class: &str,
    title: &str,
    size: (f32, f32),
    view: V,
) -> crow_win32::Result<()> {
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let class = WindowClass::register_with(class, true)?;
    let opts = WindowOptions {
        title: title.into(),
        kind: Default::default(),
        width_dips: size.0,
        height_dips: size.1,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(Host::new(view)?))?;
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None => window.show(),
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Draws a view into a PNG, at `CROWSHELL_SNAPSHOT_DPI`.
pub fn snapshot<V: View>(path: &str, size: (f32, f32), view: V) -> crow_win32::Result<()> {
    let mut h = Host::new(view)?;
    h.opaque = true;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, ht) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    let r = h.renderer.clone();
    // Once to learn how big things are, once for the picture.
    for _ in 0..2 {
        r.snapshot(w, ht, d, path, |c| h.draw(c))?;
    }
    Ok(())
}
