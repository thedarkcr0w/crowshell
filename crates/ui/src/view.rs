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

    /// Whether Tab stops at `id`, as it does in Windows' dialogs: then the window goes
    /// through what it stops at, in the order they are seen, and Enter and Space click it.
    /// What it passes by (the rows of a list) the arrows go through. Views that say no to
    /// everything have Tab to themselves.
    fn stops(&self, _id: Self::Id) -> bool {
        false
    }

    /// Tab came to `id`: whether it takes the keys itself, as a line of text does, which is
    /// then where they are written.
    fn tabbed(&mut self, _id: Self::Id, _cx: &Cx<'_>) -> bool {
        false
    }

    /// Whether the keyboard is at the first stop when the window opens, as a dialog's first
    /// control has the focus in Windows: as if Tab had come to it ([`View::tabbed`] is told).
    fn starts_keyed(&self) -> bool {
        false
    }
}

/// What Tab goes through: what `stops` says yes to and can be clicked, from the top and the
/// left, each once. (Pure; unit tested.)
fn tab_order<I: Copy + PartialEq>(hits: &[(Rect, I)], stops: impl Fn(I) -> bool) -> Vec<I> {
    let seen = |x: f32, y: f32, id: I| {
        let top = hits.iter().rev().find(|(r, _)| r.contains(x, y));
        top.is_some_and(|t| t.1 == id)
    };
    let mut all: Vec<(Rect, I)> = Vec::new();
    for &(r, id) in hits {
        let (mx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let clickable = [mx, r.x + 4.0, r.right() - 4.0]
            .into_iter()
            .any(|x| seen(x, my, id));
        let thin = r.w.min(r.h) <= 12.0;
        if stops(id) && clickable && !thin && !all.iter().any(|a| a.1 == id) {
            all.push((r, id));
        }
    }
    // Rows from the top, each from the left; a row is what begins within a few DIPs.
    all.sort_by(|a, b| {
        let row = |r: &Rect| (r.y / 6.0).round() as i32;
        row(&a.0).cmp(&row(&b.0)).then(a.0.x.total_cmp(&b.0.x))
    });
    all.into_iter().map(|a| a.1).collect()
}

/// The one after `now` (or before it), round and round; the first (or last) if `now` is
/// not among them.
fn tab_next<I: Copy + PartialEq>(order: &[I], now: Option<I>, back: bool) -> Option<I> {
    let n = order.len();
    let i = match now.and_then(|id| order.iter().position(|s| *s == id)) {
        Some(i) if back => (i + n - 1) % n,
        Some(i) => (i + 1) % n,
        None if back => n.checked_sub(1)?,
        None => 0,
    };
    order.get(i).copied()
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
    /// Where Tab is, since it was last pressed: framed, and what Enter and Space click.
    keyed: Option<V::Id>,
    /// Whether that takes the keys itself (a line of text).
    writing: bool,
    /// The key that went down was Tab's, or clicked: its character is not the view's.
    eaten: bool,
    /// Not yet drawn, and the keyboard is to be at the first stop then.
    opening: bool,
}

impl<V: View> Host<V> {
    pub fn new(view: V) -> crow_render::Result<Self> {
        let renderer = Rc::new(Renderer::new()?);
        Ok(Self {
            st: Rc::new(Styles::new(&renderer)?),
            caption: Caption::new(&renderer, view.bar())?,
            renderer,
            surface: None,
            hits: Vec::new(),
            hover: None,
            pressed: None,
            at: (-1.0, -1.0),
            tracking: false,
            opaque: false,
            halves: Halves::default(),
            keyed: None,
            writing: false,
            eaten: false,
            opening: view.starts_keyed(),
            view,
        })
    }

    /// The keyboard goes to the first stop, as the window opens. (Once it was drawn: what
    /// there is to stop at is known then.)
    fn first_stop(&mut self, cx: &Cx<'_>) {
        if std::mem::take(&mut self.opening) && self.keyed.is_none() {
            let order = tab_order(&self.hits, |id| self.view.stops(id));
            self.keyed = order.first().copied();
            if let Some(k) = self.keyed {
                self.writing = self.view.tabbed(k, cx);
            }
        }
    }

    /// Tab, Shift+Tab, and Enter and Space on what Tab is at: whether the key was one of
    /// these.
    fn stop_key(&mut self, win: Win, vk: u16, repeated: bool) -> bool {
        if msg::key_down(VK_CONTROL) || msg::key_down(VK_MENU) {
            return false;
        }
        if vk == VK_TAB.0 {
            let order = tab_order(&self.hits, |id| self.view.stops(id));
            let back = msg::key_down(VK_SHIFT);
            let Some(to) = tab_next(&order, self.keyed, back) else {
                return false;
            };
            self.keyed = Some(to);
            self.writing = self.with(win, |v, cx| v.tabbed(to, cx));
            return true;
        }
        // Return and Space.
        if vk != 0x0D && vk != 0x20 || self.writing {
            return false;
        }
        let Some(id) = self.keyed else {
            return false;
        };
        // Held down, it would do again what may have asked a question.
        if !repeated {
            self.with(win, |v, cx| {
                v.press(Some(id), false, cx);
                v.release(cx);
                v.click(id, cx);
            });
        }
        true
    }

    /// The mouse is used: Tab starts again from the beginning.
    fn unkey(&mut self, win: Win) {
        if self.keyed.take().is_some() {
            self.writing = false;
            win.invalidate();
        }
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
        if let Some(k) = self.keyed.filter(|_| !self.writing)
            && let Some((r, _)) = self.hits.iter().rev().find(|h| h.1 == k)
        {
            crate::stops::draw(c, *r);
        }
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
            WM_PAINT => {
                self.paint(win);
                if self.opening && !self.hits.is_empty() {
                    // Drawn again, with the keyboard there.
                    let (w, h) = win.client_size_px();
                    let d = win.dpi();
                    let (renderer, st) = (self.renderer.clone(), self.st.clone());
                    let cx = Cx {
                        win: Some(win),
                        r: &renderer,
                        st: &st,
                        at: self.at,
                        size: (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d)),
                    };
                    self.first_stop(&cx);
                    win.invalidate();
                }
            }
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
                self.unkey(win);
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
                self.eaten = self.stop_key(win, vk, m.repeated());
                if self.eaten {
                    win.invalidate();
                    return Some(0);
                }
                let used = self.with(win, |v, cx| v.key(vk, ctrl, shift, cx));
                // Whatever was done last is what Enter does.
                if used && !self.writing {
                    self.unkey(win);
                }
                return used.then_some(0);
            }
            WM_SYSKEYDOWN => {
                let vk = m.vkey();
                return self.with(win, |v, cx| v.alt_key(vk, cx)).then_some(0);
            }
            WM_CHAR if std::mem::take(&mut self.eaten) => {}
            WM_CHAR => {
                if m.wparam >= 0x20 && !self.writing {
                    self.unkey(win);
                }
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
    r.snapshot(w, ht, d, path, |c| h.draw(c))?;
    // `CROWSHELL_SNAPSHOT_TABS=n`: Tab pressed so many times.
    let tabs: usize = std::env::var("CROWSHELL_SNAPSHOT_TABS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let st = h.st.clone();
    let cx = Cx {
        win: None,
        r: &r,
        st: &st,
        at: (0.0, 0.0),
        size,
    };
    h.first_stop(&cx);
    for _ in 0..tabs {
        let order = tab_order(&h.hits, |id| h.view.stops(id));
        h.keyed = tab_next(&order, h.keyed, false);
        if let Some(k) = h.keyed {
            h.writing = h.view.tabbed(k, &cx);
        }
    }
    r.snapshot(w, ht, d, path, |c| h.draw(c))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::new(x, y, w, h)
    }

    #[test]
    fn tab_goes_as_one_reads() {
        // Drawn: a list's rows, a line of text, OK and Cancel at the bottom, a button at the
        // bottom left drawn last, a scroll bar, and a check box hidden under another.
        let hits = [
            (r(0.0, 100.0, 300.0, 30.0), 1),
            (r(0.0, 130.0, 300.0, 30.0), 2),
            (r(0.0, 50.0, 300.0, 34.0), 3),
            (r(200.0, 300.0, 80.0, 32.0), 4),
            (r(290.0, 300.0, 80.0, 32.0), 5),
            (r(10.0, 302.0, 120.0, 32.0), 6),
            (r(300.0, 100.0, 8.0, 200.0), 7),
            (r(10.0, 200.0, 40.0, 40.0), 8),
            (r(0.0, 190.0, 300.0, 60.0), 9),
        ];
        let order = tab_order(&hits, |id| id != 1 && id != 2);
        assert_eq!(order, [3, 9, 6, 4, 5]);
        assert_eq!(tab_next(&order, None, false), Some(3));
        assert_eq!(tab_next(&order, None, true), Some(5));
        assert_eq!(tab_next(&order, Some(5), false), Some(3));
        assert_eq!(tab_next(&order, Some(3), true), Some(5));
        assert_eq!(tab_next(&order, Some(6), false), Some(4));
        // What is gone: from the start.
        assert_eq!(tab_next(&order, Some(1), false), Some(3));
        assert_eq!(tab_next::<u8>(&[], None, false), None);
    }

    /// A line of text and two buttons.
    struct Few {
        said: Rc<RefCell<String>>,
        writing: bool,
        /// The keyboard is at the line of text when the window opens.
        starts: bool,
    }

    impl View for Few {
        type Id = u8;

        fn draw(&mut self, ui: &mut Ui<'_, '_, u8>) {
            ui.hit(r(20.0, 50.0, 200.0, 30.0), 0);
            ui.hit(r(20.0, 100.0, 90.0, 32.0), 1);
            ui.hit(r(120.0, 100.0, 90.0, 32.0), 2);
        }

        fn click(&mut self, id: u8, _: &Cx<'_>) {
            self.said.borrow_mut().push_str(&format!("click {id} "));
        }

        fn key(&mut self, vk: u16, _: bool, _: bool, _: &Cx<'_>) -> bool {
            let said = match vk {
                k if k == VK_RETURN.0 => "enter ",
                k if k == VK_TAB.0 => "tab ",
                _ => return false,
            };
            self.said.borrow_mut().push_str(said);
            true
        }

        fn char(&mut self, c: char, _: &Cx<'_>) {
            if self.writing && !c.is_control() {
                self.said.borrow_mut().push(c);
            }
        }

        fn stops(&self, _: u8) -> bool {
            true
        }

        fn tabbed(&mut self, id: u8, _: &Cx<'_>) -> bool {
            self.writing = id == 0;
            self.said.borrow_mut().push_str(&format!("at {id} "));
            self.writing
        }

        fn starts_keyed(&self) -> bool {
            self.starts
        }
    }

    /// A window that is never shown, and what it is told.
    fn few(starts: bool, class: &str) -> (Window, Rc<RefCell<String>>) {
        let said = Rc::new(RefCell::new(String::new()));
        let view = Few {
            said: said.clone(),
            writing: false,
            starts,
        };
        let class = WindowClass::register(class).unwrap();
        let opts = WindowOptions {
            title: String::new(),
            kind: crow_win32::WindowKind::LayeredPopup,
            width_dips: 300.0,
            height_dips: 200.0,
            no_redirection_bitmap: false,
        };
        let w = Window::create(&class, &opts, Box::new(Host::new(view).unwrap())).unwrap();
        (w, said)
    }

    #[test]
    fn a_dialog_opens_with_the_keyboard_at_its_first_stop() {
        let (w, said) = few(true, "CrowShell.ViewFirstStopTest");
        let win = w.win();
        win.post(WM_PAINT, 0, 0);
        msg::handle_waiting();
        // Where Tab would have gone first: the line of text, which takes what is typed.
        assert_eq!(said.take(), "at 0 ");
        win.post(WM_CHAR, 'a' as usize, 0);
        msg::handle_waiting();
        assert_eq!(said.take(), "a");
        // Tab goes on from there, and it happens once only.
        win.post(WM_KEYDOWN, VK_TAB.0 as usize, 1);
        win.post(WM_PAINT, 0, 0);
        msg::handle_waiting();
        assert_eq!(said.take(), "at 1 ");
        drop(w);
        msg::handle_waiting();
    }

    #[test]
    fn dialogs_are_used_by_the_keyboard() {
        let (w, said) = few(false, "CrowShell.ViewTabsTest");
        let win = w.win();
        win.post(WM_PAINT, 0, 0);
        msg::handle_waiting();
        // The message loop makes their characters, as for keys typed.
        let key = |k: u16| {
            win.post(WM_KEYDOWN, k as usize, 1);
            win.post(WM_PAINT, 0, 0);
            msg::handle_waiting();
            said.take()
        };
        // Nothing yet: Enter is the window's.
        assert_eq!(key(VK_RETURN.0), "enter ");
        // Into the line of text: what is typed is written there, Enter is the window's.
        assert_eq!(key(VK_TAB.0), "at 0 ");
        assert_eq!(key(0x20), " ");
        assert_eq!(key(VK_RETURN.0), "enter ");
        // On to the buttons: Enter and Space click them, and nothing is written.
        assert_eq!(key(VK_TAB.0), "at 1 ");
        assert_eq!(key(VK_RETURN.0), "click 1 ");
        assert_eq!(key(VK_TAB.0), "at 2 ");
        assert_eq!(key(0x20), "click 2 ");
        // Round to the first again, and back.
        assert_eq!(key(VK_TAB.0), "at 0 ");
        msg::pretend_key(VK_SHIFT.0, true);
        let back = key(VK_TAB.0);
        msg::pretend_key(VK_SHIFT.0, false);
        assert_eq!(back, "at 2 ");
        // The mouse: Tab begins again, Enter is the window's.
        win.post(WM_LBUTTONDOWN, 0, 0);
        win.post(WM_LBUTTONUP, 0, 0);
        msg::handle_waiting();
        said.take();
        assert_eq!(key(VK_RETURN.0), "enter ");
        drop(w);
        msg::handle_waiting();
    }
}
