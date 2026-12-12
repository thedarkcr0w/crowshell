//! After a window was put into a part of the display, the other windows as live pictures in
//! a part that is still free: the one that is clicked (or chosen with the arrows and Enter)
//! goes there. Esc, or anything else that is clicked, and it goes away.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_win32::dwm::Thumbnail;
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 1;
pub const HIDE: u32 = WM_APP + 2;
/// To the dock: window `wparam` was chosen; none was.
pub const PICKED: u32 = WM_APP + 250;
pub const CLOSED: u32 = WM_APP + 251;

const MARGIN: f32 = 12.0;
const PAD: f32 = 24.0;
const GAP: f32 = 16.0;
const HEAD: f32 = 36.0;
const ASPECT: f32 = 0.62;
const WIDEST: f32 = 300.0;
const LEAST: f32 = 130.0;
/// As many as are shown.
const MOST: usize = 12;

pub struct Request {
    /// The free part, in pixels of the screen.
    pub area: PxRect,
    pub windows: Vec<Hwnd>,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Tile {
    hwnd: Hwnd,
    title: Vec<u16>,
    icon: Option<Image>,
    thumb: Option<Thumbnail>,
}

pub struct Assist {
    mailbox: Mailbox,
    renderer: Renderer,
    title: TextStyle,
    surface: Option<LayeredSurface>,
    tiles: Vec<Tile>,
    hot: Option<usize>,
    /// Where the pointer was when it opened: it chooses nothing before it is moved.
    pointer: Option<(i32, i32)>,
    rect: Option<PxRect>,
    size: (f32, f32),
    reply_to: Option<Win>,
    visible: bool,
}

/// A window's icon, or its program's.
pub fn icon_of(r: &Renderer, h: Hwnd) -> Option<Image> {
    use crow_win32::icon;
    let program = || {
        let exe = crow_win32::process::image_path(h.process_id()?).ok()?;
        icon::file_icon_sized(&exe, 32)
    };
    let image = |i| r.image_from_icon(&i).ok();
    let own = icon::window_icon(h, 30).and_then(image);
    own.or_else(|| program().and_then(image))
}

/// Columns, and how wide the tiles are, for `n` of them in so much room.
fn grid(n: usize, (w, h): (f32, f32)) -> (usize, f32) {
    let mut best = (1, 0.0f32);
    for columns in 1..=n.max(1) {
        let rows = n.max(1).div_ceil(columns);
        let by_w = (w - GAP * (columns - 1) as f32) / columns as f32;
        let by_h = ((h - GAP * (rows - 1) as f32) / rows as f32 - HEAD) / ASPECT;
        let size = by_w.min(by_h).min(WIDEST);
        if size > best.1 {
            best = (columns, size);
        }
    }
    (best.0, best.1.max(LEAST))
}

impl Assist {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        use crow_render::WEIGHT_SEMIBOLD as S;
        Ok(Self {
            title: renderer.text_style(FONT, 12.0, S, Align::Leading)?,
            renderer,
            mailbox,
            surface: None,
            tiles: Vec::new(),
            hot: None,
            pointer: None,
            rect: None,
            size: (0.0, 0.0),
            reply_to: None,
            visible: false,
        })
    }

    fn tile(&self, i: usize) -> Rect {
        let edge = MARGIN + PAD;
        let room = (self.size.0 - 2.0 * edge, self.size.1 - 2.0 * edge);
        let n = self.tiles.len();
        let (columns, w) = grid(n, room);
        let h = HEAD + w * ASPECT;
        let rows = n.div_ceil(columns).max(1);
        let all = rows as f32 * h + (rows - 1) as f32 * GAP;
        let (row, col) = (i / columns, i % columns);
        let in_row = (n - row * columns).min(columns);
        let wide = in_row as f32 * w + (in_row - 1) as f32 * GAP;
        Rect::new(
            (self.size.0 - wide) / 2.0 + col as f32 * (w + GAP),
            ((self.size.1 - all) / 2.0).max(edge) + row as f32 * (h + GAP),
            w,
            h,
        )
    }

    fn picture(&self, i: usize) -> Rect {
        let t = self.tile(i);
        Rect::new(t.x + 8.0, t.y + HEAD, t.w - 16.0, t.h - HEAD - 8.0)
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        self.tiles.clear(); // unregisters the old pictures
        self.reply_to = Some(req.reply_to);
        self.hot = Some(0);
        self.pointer = monitor::cursor();
        win.go_to_display((req.area.left, req.area.top));
        let d = win.dpi();
        self.size = (
            dpi::to_dips(req.area.width(), d),
            dpi::to_dips(req.area.height(), d),
        );
        let windows = req.windows.into_iter().take(MOST);
        self.tiles = windows
            .map(|h| Tile {
                hwnd: h,
                title: h.title().encode_utf16().collect(),
                icon: icon_of(&self.renderer, h),
                thumb: Thumbnail::register(win.hwnd(), h).ok(),
            })
            .collect();
        self.rect = Some(req.area);
        self.visible = true;
        self.render(win);
        for (i, t) in self.tiles.iter().enumerate() {
            let Some(th) = &t.thumb else { continue };
            let area = self.picture(i);
            let (sw, sh) = th.source_size().unwrap_or((16, 9));
            let (sw, sh) = (sw.max(1) as f32, sh.max(1) as f32);
            let s = (area.w / sw).min(area.h / sh);
            let (w, h) = (sw * s, sh * s);
            let (x, y) = (area.x + (area.w - w) / 2.0, area.y + (area.h - h) / 2.0);
            let _ = th.place(PxRect {
                left: dpi::to_px(x, d),
                top: dpi::to_px(y, d),
                right: dpi::to_px(x + w, d),
                bottom: dpi::to_px(y + h, d),
            });
        }
        if !win.show_and_activate() {
            eprintln!("snap assist: activation refused");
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
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("snap assist: {e}");
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let all = Rect::new(0.0, 0.0, self.size.0, self.size.1).inset(MARGIN, MARGIN);
        c.panel(all, 16.0, MENU.with_alpha(0.8));
        c.stroke_round_rect(all.inset(0.5, 0.5), 15.5, BORDER, 1.0);
        for (i, t) in self.tiles.iter().enumerate() {
            let r = self.tile(i);
            let hot = self.hot == Some(i);
            let fill = match hot {
                true => Color::rgba(58, 58, 66, 0.98),
                false => Color::rgba(38, 38, 44, 0.96),
            };
            c.fill_round_rect(r, 12.0, fill);
            match hot {
                true => c.stroke_round_rect(r.inset(1.0, 1.0), 11.0, ACCENT, 2.0),
                false => c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0),
            }
            if let Some(img) = &t.icon {
                c.image(img, Rect::new(r.x + 10.0, r.y + 9.0, 18.0, 18.0), 1.0);
            }
            let line = Rect::new(r.x + 36.0, r.y, r.w - 46.0, HEAD);
            c.text(&t.title, &self.title, line, if hot { TEXT } else { MUTED });
            if t.thumb.is_none() {
                c.fill_round_rect(self.picture(i), 8.0, Color::rgba(0, 0, 0, 0.25));
            }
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
        self.tiles.clear();
        if let Some(to) = self.reply_to.filter(|_| tell) {
            to.post(CLOSED, 0, 0);
        }
    }

    fn pick(&mut self, win: Win, i: usize) {
        let Some(h) = self.tiles.get(i).map(|t| t.hwnd) else {
            return;
        };
        self.hide(win, false);
        if let Some(to) = self.reply_to {
            to.post(PICKED, h.to_param(), 0);
        }
    }

    fn hit(&self, win: Win, m: &Msg) -> Option<usize> {
        let (x, y) = m.point();
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        (0..self.tiles.len()).find(|i| self.tile(*i).contains(x, y))
    }
}

impl WindowHandler for Assist {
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
                let n = self.tiles.len();
                let columns = {
                    let edge = 2.0 * (MARGIN + PAD);
                    grid(n, (self.size.0 - edge, self.size.1 - edge)).0
                };
                let now = self.hot.unwrap_or(0);
                let to = match k {
                    _ if k == VK_ESCAPE.0 => {
                        self.hide(win, true);
                        return Some(0);
                    }
                    _ if k == VK_RETURN.0 || k == 0x20 => {
                        self.pick(win, now);
                        return Some(0);
                    }
                    _ if k == VK_TAB.0 && key_down(VK_SHIFT) => now.saturating_sub(1),
                    _ if k == VK_RIGHT.0 || k == VK_TAB.0 => now + 1,
                    _ if k == VK_LEFT.0 => now.saturating_sub(1),
                    _ if k == VK_DOWN.0 => now + columns,
                    _ if k == VK_UP.0 => now.saturating_sub(columns),
                    _ => return Some(0),
                };
                self.hot = Some(to.min(n.saturating_sub(1)));
                self.render(win);
            }
            WM_MOUSEMOVE if self.pointer.is_some() && self.pointer == monitor::cursor() => {}
            WM_MOUSEMOVE => {
                self.pointer = None;
                let hit = self.hit(win, &m);
                if hit.is_some() && hit != self.hot {
                    self.hot = hit;
                    self.render(win);
                }
            }
            WM_LBUTTONUP => match self.hit(win, &m) {
                Some(i) => self.pick(win, i),
                None => self.hide(win, true),
            },
            _ => return None,
        }
        Some(0)
    }
}

/// Renders it with the windows there are, for design review (live pictures exist only on
/// the screen).
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    use crow_win32::toplevel::{self, Eligibility};
    let mut a = Assist::new(Default::default())?;
    a.size = (800.0, 860.0);
    a.hot = Some(0);
    a.tiles = toplevel::enumerate()
        .into_iter()
        .filter(|h| toplevel::eligibility(*h) == Eligibility::Listed)
        .take(5)
        .map(|h| Tile {
            hwnd: h,
            title: h.title().encode_utf16().collect(),
            icon: icon_of(&a.renderer, h),
            thumb: None,
        })
        .collect();
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, h) = (dpi::to_px(a.size.0, d), dpi::to_px(a.size.1, d));
    a.renderer.snapshot(w as u32, h as u32, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        a.draw(c);
    })?;
    println!("snap assist snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fit_their_room() {
        for n in 1..=MOST {
            for room in [(560.0, 820.0), (1200.0, 620.0), (1200.0, 1300.0)] {
                let (columns, w) = grid(n, room);
                let rows = n.div_ceil(columns);
                assert!(columns as f32 * w + (columns - 1) as f32 * GAP <= room.0 + 0.1);
                let high = rows as f32 * (HEAD + w * ASPECT) + (rows - 1) as f32 * GAP;
                assert!(high <= room.1 + 0.1 || w == LEAST, "{n} in {room:?}");
            }
        }
    }
}
