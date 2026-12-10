//! Picking a color from the screen (Win+Shift+C): the displays are shown as they are at that
//! moment by windows of ours, over which the pointer is a cross. Nothing beneath is clicked,
//! and what had the keyboard keeps it: our windows never take it, and the few keys that mean
//! something here come as hotkeys. Beside the pointer is a pill with the color under it, or a
//! magnifier of the pixels around it (the wheel).
//!
//! A frozen picture costs nothing while the pointer moves: only the pill is drawn again. On
//! an HDR display the colors are the ones Windows gives other programs, which are of SDR.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crow_config::colors::{Click, Colors, Rgb};
use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, LayeredSurface, Pixels, Rect, Renderer, Surface,
    TextStyle, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::{BORDER, FAINT, FONT, GREEN, MENU, MUTED, SHADOW, TEXT};
use crow_win32::cursor::{self, Cursor};
use crow_win32::hotkey::HotKey;
use crow_win32::msg::{self, *};
use crow_win32::shell::Bgra;
use crow_win32::{
    Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, capture,
    clipboard, display, dpi, monitor,
};

use crate::convert;

pub const CLASS: &str = "CrowShell.ColorPick";
const PILL_CLASS: &str = "CrowShell.ColorPill";
/// To a picker that runs: it closes.
pub const STOP: u32 = WM_APP + 1;

/// How many pixels across the magnifier shows; 0: there is none.
const ZOOMS: [usize; 5] = [0, 25, 17, 11, 7];
/// The pill is not drawn more often.
const FRAME: Duration = Duration::from_millis(14);
const T_FRAME: usize = 1;
const T_COPIED: usize = 2;
const T_IDLE: usize = 3;
const COPIED_MS: u32 = 1200;
/// A screen nobody picks from doesn't stay frozen.
const IDLE_MS: u32 = 120_000;

// Keys, by the ids of their hotkeys.
const KEYS: [(u16, Key); 10] = [
    (0x1B, Key::Close),
    (0x0D, Key::Pick),
    (0x25, Key::Move(-1, 0)),
    (0x26, Key::Move(0, -1)),
    (0x27, Key::Move(1, 0)),
    (0x28, Key::Move(0, 1)),
    (0xBB, Key::Zoom(1)), // + and -, on the keypad too
    (0x6B, Key::Zoom(1)),
    (0xBD, Key::Zoom(-1)),
    (0x6D, Key::Zoom(-1)),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Key {
    Close,
    Pick,
    Move(i32, i32),
    Zoom(i32),
}

/// What a display showed.
pub struct Shot {
    /// Where it is, in pixels of the virtual screen.
    pub rect: PxRect,
    px: Bgra,
    hdr: bool,
}

impl Shot {
    pub fn new(rect: PxRect, px: Bgra) -> Self {
        Self {
            rect,
            px,
            hdr: false,
        }
    }

    fn of(&self, x: i32, y: i32) -> Option<Rgb> {
        if !inside(self.rect, x, y) {
            return None;
        }
        let (x, y) = ((x - self.rect.left) as usize, (y - self.rect.top) as usize);
        let at = (y * self.px.width as usize + x) * 4;
        match self.px.data.get(at..at + 3)? {
            [b, g, r] => Some((*r, *g, *b)),
            _ => None,
        }
    }
}

fn inside(r: PxRect, x: i32, y: i32) -> bool {
    (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
}

/// The color at a point of the screen.
pub fn color_at(shots: &[Shot], x: i32, y: i32) -> Option<Rgb> {
    shots.iter().find_map(|s| s.of(x, y))
}

/// Where the pill goes: right below the pointer, or on another side where there is no room.
/// `gap` is how far from it, `size` in pixels.
fn beside(at: (i32, i32), size: (i32, i32), gap: i32, display: PxRect) -> PxRect {
    let along = |at: i32, size: i32, most: i32| match at + gap + size <= most {
        true => at + gap,
        false => at - gap - size,
    };
    let left = along(at.0, size.0, display.right).max(display.left);
    let top = along(at.1, size.1, display.bottom).max(display.top);
    PxRect {
        left,
        top,
        right: left + size.0,
        bottom: top + size.1,
    }
}

/// A step of the wheel.
fn zoomed(now: usize, by: i32) -> usize {
    (now as i32 + by).clamp(0, ZOOMS.len() as i32 - 1) as usize
}

// --- The pill -------------------------------------------------------------------------------

/// What the pill says and how large it is.
pub struct Pill {
    name: TextStyle,
    value: TextStyle,
}

/// Room around it, for its shadow.
const MARGIN: f32 = 16.0;
const PILL_H: f32 = 52.0;
const LENS: f32 = 175.0;

pub struct Says<'a> {
    pub color: Rgb,
    pub value: &'a str,
    /// It was copied just now.
    pub copied: bool,
    pub hdr: bool,
    /// The pixels around, so many across and down.
    pub around: &'a [Option<Rgb>],
    pub across: usize,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn solid(c: Rgb) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

impl Pill {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        Ok(Self {
            name: r.text_style(FONT, 13.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            value: r.text_style(FONT, 12.0, WEIGHT_NORMAL, Align::Leading)?,
        })
    }

    fn lines(&self, s: &Says<'_>) -> (String, String) {
        let mut name = convert::name(s.color).to_string();
        if s.hdr {
            name.push_str("  \u{B7}  HDR, as SDR");
        }
        let value = match s.copied {
            true => format!("Copied {}", s.value),
            false => s.value.to_string(),
        };
        (name, value)
    }

    /// Its size in DIPs, its margin included.
    pub fn size(&self, r: &Renderer, s: &Says<'_>) -> (f32, f32) {
        let (name, value) = self.lines(s);
        let text = r
            .measure(&utf16(&name), &self.name)
            .max(r.measure(&utf16(&value), &self.value));
        let mut w = (text.ceil() + 56.0 + 22.0).max(150.0);
        let mut h = PILL_H;
        if s.across > 0 {
            w = w.max(LENS + 20.0);
            h += LENS + 14.0;
        }
        (w + 2.0 * MARGIN, h + 2.0 * MARGIN)
    }

    pub fn draw(&self, c: &mut Canvas<'_>, s: &Says<'_>) {
        let (w, h) = c.size();
        let r = Rect::new(MARGIN, MARGIN, w - 2.0 * MARGIN, h - 2.0 * MARGIN);
        let radius = if s.across > 0 { 20.0 } else { PILL_H / 2.0 };
        c.shadow(r, radius, 3.0, 13.0, SHADOW);
        c.panel(r, radius, MENU);
        c.stroke_round_rect(r.inset(0.5, 0.5), radius - 0.5, BORDER, 1.0);
        let mut y = r.y;
        if s.across > 0 {
            let lens = Rect::new(r.x + (r.w - LENS) / 2.0, r.y + 14.0, LENS, LENS);
            self.draw_lens(c, lens, s);
            y += LENS + 14.0;
        }
        let (cx, cy) = (r.x + 28.0, y + PILL_H / 2.0);
        c.fill_ellipse(cx, cy, 16.0, 16.0, solid(s.color));
        c.stroke_ellipse(cx, cy, 16.0, 16.0, Color::rgba(255, 255, 255, 0.4), 1.5);
        let (name, value) = self.lines(s);
        let x = r.x + 56.0;
        let w = r.right() - x - 12.0;
        let t = Rect::new(x, y + 7.0, w, 20.0);
        c.text(&utf16(&name), &self.name, t, TEXT);
        let t = Rect::new(x, y + 26.0, w, 18.0);
        let color = if s.copied { GREEN } else { MUTED };
        c.text(&utf16(&value), &self.value, t, color);
    }

    fn draw_lens(&self, c: &mut Canvas<'_>, r: Rect, s: &Says<'_>) {
        let one = r.w / s.across as f32;
        c.clip(r, |c| {
            for (i, p) in s.around.iter().enumerate() {
                let (x, y) = ((i % s.across) as f32, (i / s.across) as f32);
                // The next one covers what is too much of it: no gaps.
                let at = Rect::new(r.x + x * one, r.y + y * one, one + 1.0, one + 1.0);
                let color = p.map_or(Color::rgba(0, 0, 0, 0.6), solid);
                c.fill_rect(at, color);
            }
        });
        c.stroke_round_rect(r.inset(-0.5, -0.5), 1.0, FAINT, 1.0);
        let middle = (s.across / 2) as f32 * one;
        let m = Rect::new(r.x + middle, r.y + middle, one, one);
        c.stroke_round_rect(m.inset(-1.0, -1.0), 1.0, Color::rgba(0, 0, 0, 0.9), 1.0);
        c.stroke_round_rect(m, 1.0, Color::rgba(255, 255, 255, 0.95), 1.5);
    }
}

/// The pixels around a point, `across` both ways.
pub fn around(shots: &[Shot], at: (i32, i32), across: usize) -> Vec<Option<Rgb>> {
    let half = (across / 2) as i32;
    let n = across as i32;
    (0..n * n)
        .map(|i| color_at(shots, at.0 - half + i % n, at.1 - half + i / n))
        .collect()
}

// --- The windows ----------------------------------------------------------------------------

struct Passive;

impl WindowHandler for Passive {
    fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
        None
    }
}

/// What the windows share.
struct Picker {
    r: Renderer,
    look: Pill,
    pill: Window,
    surface: LayeredSurface,
    shots: Vec<Shot>,
    /// Our window on each display.
    wins: Vec<(PxRect, Win)>,
    pattern: String,
    click: Click,
    at: (i32, i32),
    zoom: usize,
    /// When the pill was drawn last, and whether it is to be again.
    drawn: Option<Instant>,
    waiting: bool,
    copied: bool,
    /// The colors picked, oldest first.
    picked: Vec<Rgb>,
    /// The editor is wanted.
    editor: bool,
    closed: bool,
    /// The left button went down here.
    pressed: bool,
    moved: Instant,
}

impl Picker {
    fn color(&self) -> Option<Rgb> {
        color_at(&self.shots, self.at.0, self.at.1)
    }

    /// Draws the pill where the pointer is now.
    fn draw(&mut self) {
        let Some(color) = self.color() else { return };
        self.drawn = Some(Instant::now());
        let (x, y) = self.at;
        let shot = self.shots.iter().find(|s| inside(s.rect, x, y));
        let win = self.wins.iter().find(|w| inside(w.0, x, y));
        let (Some(shot), Some((_, win))) = (shot, win) else {
            return;
        };
        let across = ZOOMS[self.zoom];
        let pixels = around(&self.shots, self.at, across);
        let value = convert::write(&self.pattern, color);
        let says = Says {
            color,
            value: &value,
            copied: self.copied,
            hdr: shot.hdr,
            around: &pixels,
            across,
        };
        let d = win.dpi();
        let (w, h) = self.look.size(&self.r, &says);
        let size = (dpi::to_px(w, d), dpi::to_px(h, d));
        let gap = dpi::to_px(20.0 - MARGIN, d);
        let rect = beside(self.at, size, gap, shot.rect);
        let look = &self.look;
        if let Err(e) = self.surface.draw(&self.r, rect, d, |c| look.draw(c, &says)) {
            eprintln!("pill: {e}");
        }
    }

    /// The pointer is elsewhere, or something else is to be said.
    fn touch(&mut self, win: Win) {
        match self.drawn {
            Some(t) if t.elapsed() < FRAME => {
                if !self.waiting {
                    self.waiting = true;
                    win.set_timer(T_FRAME, FRAME.as_millis() as u32);
                }
            }
            _ => self.draw(),
        }
    }

    /// Takes the color under the pointer; `stay`: to go on afterwards.
    fn pick(&mut self, win: Win, stay: bool) {
        let Some(c) = self.color() else { return };
        let text = convert::write(&self.pattern, c);
        if let Err(e) = clipboard::set_text(win, &text) {
            eprintln!("not copied: {e}");
        }
        self.picked.push(c);
        if stay || self.click == Click::Stay {
            self.copied = true;
            win.set_timer(T_COPIED, COPIED_MS);
            self.pill.win().raise_topmost();
            self.draw();
        } else {
            self.editor = self.click == Click::Editor;
            self.close();
        }
    }

    fn close(&mut self) {
        if !std::mem::replace(&mut self.closed, true) {
            msg::post_quit(0);
        }
    }

    fn zoom(&mut self, by: i32) {
        let to = zoomed(self.zoom, by);
        if to != self.zoom {
            self.zoom = to;
            self.draw();
        }
    }

    fn key(&mut self, win: Win, k: Key) {
        match k {
            Key::Close => self.close(),
            Key::Pick => self.pick(win, false),
            Key::Zoom(by) => self.zoom(by),
            Key::Move(x, y) => {
                let to = (self.at.0 + x, self.at.1 + y);
                if color_at(&self.shots, to.0, to.1).is_some() {
                    monitor::set_cursor(to.0, to.1); // which is a move like any other
                }
            }
        }
    }
}

/// A display as it was, and what happens over it.
struct Pane {
    p: Rc<RefCell<Picker>>,
    rect: PxRect,
    image: Option<Image>,
    surface: Option<Surface>,
}

impl Pane {
    fn paint(&mut self, win: Win, r: &Renderer) {
        let (Some(s), Some(img)) = (self.surface.as_mut(), &self.image) else {
            return win.paint(|| ());
        };
        let drawn = win.paint(|| {
            s.draw(r, |c| {
                let (w, h) = c.size();
                c.image(img, Rect::new(0.0, 0.0, w, h), 1.0);
            })
        });
        match drawn {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("screen not drawn: {e}"),
        }
    }
}

impl WindowHandler for Pane {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let shared = self.p.clone();
        // Messages that come from within one are Windows' business.
        let mut p = shared.try_borrow_mut().ok()?;
        match m.id {
            WM_CREATE => self.surface = Some(Surface::new(win, Backend::Software)),
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => {
                let r = p.r.clone();
                self.paint(win, &r);
            }
            WM_SETCURSOR => {
                cursor::set(Cursor::Cross);
                return Some(1);
            }
            WM_MOUSEMOVE => {
                let (x, y) = m.point();
                let at = (self.rect.left + x, self.rect.top + y);
                if at != p.at {
                    p.at = at;
                    p.moved = Instant::now();
                    p.touch(win);
                }
            }
            WM_LBUTTONDOWN => p.pressed = true,
            WM_LBUTTONUP if p.pressed => {
                p.pressed = false;
                p.pick(win, false);
            }
            WM_MBUTTONUP => p.pick(win, true),
            WM_RBUTTONUP | WM_DISPLAYCHANGE | STOP => p.close(),
            WM_MOUSEWHEEL => {
                let by = if m.wheel_delta() > 0 { 1 } else { -1 };
                p.zoom(by);
            }
            WM_HOTKEY => {
                if let Some((_, k)) = KEYS.get(m.wparam) {
                    p.key(win, *k);
                }
            }
            WM_TIMER => {
                win.kill_timer(m.wparam);
                match m.wparam {
                    T_FRAME => {
                        p.waiting = false;
                        p.draw();
                    }
                    T_COPIED => {
                        p.copied = false;
                        p.draw();
                    }
                    _ if p.moved.elapsed().as_millis() < u128::from(IDLE_MS) => {
                        win.set_timer(T_IDLE, IDLE_MS);
                    }
                    _ => p.close(),
                }
            }
            WM_CLOSE => p.close(),
            _ => return None,
        }
        Some(0)
    }
}

/// What came of it.
pub struct Outcome {
    /// The colors picked, oldest first.
    pub picked: Vec<Rgb>,
    /// The editor is to open.
    pub editor: bool,
}

fn options(kind: WindowKind) -> WindowOptions {
    WindowOptions {
        title: "Color picker".into(),
        kind,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    }
}

/// Lets the user pick. `measure`: everything but that (nothing is shown, no key is taken);
/// says how long it took since `began` until it was ready.
pub fn run(r: &Renderer, s: &Colors, measure: bool, began: Instant) -> crow_win32::Result<Outcome> {
    let nothing = || Outcome {
        picked: Vec::new(),
        editor: false,
    };
    // The pictures, before any window of ours is there.
    let shots: Vec<Shot> = std::thread::scope(|t| {
        let all: Vec<_> = monitor::all()
            .into_iter()
            .map(|(m, _)| t.spawn(move || Some(Shot::new(m.monitor, capture::screen(m.monitor)?))))
            .collect();
        all.into_iter()
            .filter_map(|j| j.join().ok().flatten())
            .collect()
    });
    let Some(at) = monitor::cursor().filter(|_| !shots.is_empty()) else {
        eprintln!("the screen can't be read");
        return Ok(nothing());
    };
    let captured = began.elapsed();
    let class = WindowClass::register(CLASS)?;
    let pill_class = WindowClass::register(PILL_CLASS)?;
    let pill = Window::create(
        &pill_class,
        &options(WindowKind::Overlay),
        Box::new(Passive),
    )?;
    let surface = LayeredSurface::new(pill.win());
    let rects: Vec<PxRect> = shots.iter().map(|s| s.rect).collect();
    // The pixels are lent to the pictures, not copied twice.
    let mut images = Vec::new();
    let shots: Vec<Shot> = shots
        .into_iter()
        .map(|mut s| {
            let (width, height) = (s.px.width, s.px.height);
            let pixels = Pixels {
                width,
                height,
                data: std::mem::take(&mut s.px.data),
            };
            images.push(r.image_from_pixels(&pixels, 96.0).ok());
            s.px.data = pixels.data;
            s
        })
        .collect();
    let p = Rc::new(RefCell::new(Picker {
        r: r.clone(),
        look: Pill::new(r)?,
        pill,
        surface,
        shots,
        wins: Vec::new(),
        pattern: s.pattern().to_string(),
        click: s.click,
        at,
        zoom: 0,
        drawn: None,
        waiting: false,
        copied: false,
        picked: Vec::new(),
        editor: false,
        closed: false,
        pressed: false,
        moved: Instant::now(),
    }));
    let mut panes = Vec::new();
    for (rect, image) in rects.into_iter().zip(images) {
        let pane = Pane {
            p: p.clone(),
            rect,
            image,
            surface: None,
        };
        let w = Window::create(&class, &options(WindowKind::Dock), Box::new(pane))?;
        w.win().place(rect, true);
        panes.push((w, rect));
    }
    for (w, _) in &panes {
        w.show();
    }
    let (x, y) = at;
    let under = panes.iter().find(|(_, r)| inside(*r, x, y));
    let Some(here) = under.or(panes.first()).map(|(w, _)| w.win()) else {
        return Ok(nothing());
    };
    {
        let mut p = p.borrow_mut();
        p.wins = panes.iter().map(|(w, r)| (*r, w.win())).collect();
        p.draw();
        p.pill.show();
        p.pill.win().raise_topmost();
    }
    if measure {
        println!(
            "{} displays, captured after {:.0} ms, ready after {:.0} ms",
            panes.len(),
            captured.as_secs_f64() * 1000.0,
            began.elapsed().as_secs_f64() * 1000.0
        );
        return Ok(nothing());
    }
    // One that another program has is done without.
    let keys: Vec<HotKey> = KEYS
        .iter()
        .enumerate()
        .filter_map(|(i, (vk, _))| HotKey::register_repeating(here, i as i32, u32::from(*vk)).ok())
        .collect();
    here.set_timer(T_IDLE, IDLE_MS);
    // Asking takes a moment; the pill is there already.
    let hdr = display::hdr_at_positions();
    {
        let mut p = p.borrow_mut();
        for s in &mut p.shots {
            let is = |(at, h): &((i32, i32), display::Hdr)| {
                *at == (s.rect.left, s.rect.top) && h.enabled
            };
            s.hdr = hdr.iter().any(is);
        }
        if p.shots.iter().any(|s| s.hdr) {
            p.draw();
        }
    }
    msg::run_message_loop();
    drop(keys);
    // The windows go before what they share.
    drop(panes);
    let mut p = p.borrow_mut();
    Ok(Outcome {
        picked: std::mem::take(&mut p.picked),
        editor: p.editor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A display of 4 by 3 pixels whose colors say where they are.
    fn shot(left: i32, top: i32, blue: u8) -> Shot {
        let (w, h) = (4u32, 3u32);
        let px = (0..w * h).flat_map(|i| [blue, (i / w) as u8, (i % w) as u8, 255]);
        Shot::new(
            PxRect {
                left,
                top,
                right: left + w as i32,
                bottom: top + h as i32,
            },
            Bgra {
                width: w,
                height: h,
                data: px.collect(),
            },
        )
    }

    #[test]
    fn colors_are_where_they_are() {
        // Two displays, one left of and above the main one.
        let all = [shot(0, 0, 10), shot(-4, -2, 20)];
        assert_eq!(color_at(&all, 0, 0), Some((0, 0, 10)));
        assert_eq!(color_at(&all, 3, 2), Some((3, 2, 10)));
        assert_eq!(color_at(&all, -4, -2), Some((0, 0, 20)));
        assert_eq!(color_at(&all, -1, 0), Some((3, 2, 20)));
        assert_eq!(color_at(&all, 4, 0), None);
        assert_eq!(color_at(&all, -1, 1), None);
        // Around a corner: what is on no display is nothing.
        let a = around(&all, (0, 0), 3);
        assert_eq!(a.len(), 9);
        assert_eq!(a[4], Some((0, 0, 10)));
        assert_eq!(a[0], Some((3, 1, 20)));
        assert_eq!(a[1], None);
        assert!(around(&all, (0, 0), 0).is_empty());
    }

    #[test]
    fn the_pill_stays_on_its_display() {
        let d = PxRect {
            left: -100,
            top: 0,
            right: 900,
            bottom: 500,
        };
        let at = |x, y| {
            let r = beside((x, y), (200, 60), 20, d);
            (r.left, r.top)
        };
        assert_eq!(at(0, 0), (20, 20));
        assert_eq!(at(890, 10), (670, 30)); // left of the pointer
        assert_eq!(at(0, 490), (20, 410)); // above it
        assert_eq!(at(890, 490), (670, 410));
        assert_eq!(zoomed(0, -1), 0);
        assert_eq!(zoomed(0, 1), 1);
        assert_eq!(zoomed(ZOOMS.len() - 1, 1), ZOOMS.len() - 1);
        assert!(ZOOMS.iter().all(|z| *z == 0 || z % 2 == 1)); // one in the middle
    }
}
