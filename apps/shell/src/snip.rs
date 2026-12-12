//! The screenshot tool (replaces Snipping Tool's Win+Shift+S and Print Screen): the monitor
//! under the cursor freezes and dims; drag to select a region, click to take the window under
//! the cursor, Enter for the whole screen, Esc or a right-click to cancel. The picture goes to
//! the clipboard (so clipboard history keeps it too) and into Pictures\Screenshots as a PNG.
//!
//! What else can be done with the frozen screen is a [`Mode`] (the row of signs above the
//! hint): a part of any shape, the words in a part, measuring, a film. Everything
//! after that (the card, the editor, reading words, filming) is CrowShell Snip's, a process
//! of its own.
//!
//! Its own window (an opaque topmost popup over one monitor) and handler: the dock posts
//! [`SHOW`] with the monitor in the [`Mailbox`]; the tool posts [`SAVED`] (wparam 1 when the
//! file was written) or [`CLOSED`] back.

use std::cell::RefCell;
use std::rc::Rc;

use crow_config::Settings;
use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Pixels, Rect, Renderer, Surface, TextStyle,
};
use crow_win32::msg::*;
use crow_win32::shell::Bgra;
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi, monitor};

use crate::osd::Content;

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 120;
/// Posted to the dock after a capture ([`said`] is what to show): wparam 1 when the PNG was
/// saved, 0 when only copied, [`WAIT`] when it comes back in lparam seconds, [`SILENT`] when
/// there is nothing to say.
pub const SAVED: u32 = WM_APP + 121;
pub const CLOSED: u32 = WM_APP + 122;
const WAIT: usize = 3;
const SILENT: usize = 4;

/// The screen is frozen again, after the user had time to open what is to be seen.
const T_AGAIN: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Region,
    /// A part of any shape.
    Free,
    /// The words in a part are copied.
    Text,
    /// How large something is.
    Ruler,
    Film,
    /// Every display, right away (Win+Print Screen).
    Everything,
}

pub struct Request {
    /// The monitor to capture, virtual-screen pixels.
    pub monitor: PxRect,
    pub mode: Mode,
    pub reply_to: Win,
}

/// What to tell the user after [`SAVED`].
pub fn said(m: &Msg) -> Option<Content> {
    let notice =
        |g, title: &str, detail: &str| Some(Content::Notice(g, title.into(), detail.into()));
    match m.wparam {
        SILENT => None,
        WAIT => notice(
            '\u{E916}',
            &format!("In {} seconds", m.lparam),
            "Then the screen stands still",
        ),
        1 => notice(
            '\u{E722}',
            "Screenshot taken",
            "Copied, and saved to Pictures\\Screenshots",
        ),
        _ => notice('\u{E722}', "Screenshot taken", "Copied to the clipboard"),
    }
}

/// Ends the film that is being made; false: there is none.
pub fn stop_film() -> bool {
    match Hwnd::find_by_class(crow_config::snip::FILMING_CLASS) {
        Some(h) => h.post(crow_config::snip::STOP, 0, 0),
        None => false,
    }
}

/// Films the display with the cursor, or ends the film.
pub fn film_now() {
    if stop_film() {
        return;
    }
    let at = monitor::cursor()
        .and_then(|(x, y)| monitor::containing(x, y))
        .or_else(monitor::primary);
    if let Some(m) = at {
        helper(&film_args("display", &numbers(m.monitor), true));
    }
}

fn numbers(r: PxRect) -> String {
    format!("{} {} {} {}", r.left, r.top, r.right, r.bottom)
}

fn film_args(what: &str, which: &str, now: bool) -> String {
    let s = Settings::load();
    let mut a = format!("--film {what} {which}");
    for (on, name) in [
        (s.film_sound, " --sound"),
        (s.film_microphone, " --microphone"),
        (now, " --now"),
    ] {
        if on {
            a.push_str(name);
        }
    }
    a
}

/// Starts CrowShell Snip; false: it is not there.
fn helper(args: &str) -> bool {
    let Some(exe) = crate::companion_path("crowshell-snip.exe") else {
        eprintln!("crowshell-snip.exe is missing");
        return false;
    };
    match crow_win32::shell::run(&exe, args) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("snip: {e}");
            false
        }
    }
}

/// What can be clicked above the hint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sign {
    Mode(Mode),
    /// Freezes the screen again after so many seconds.
    Wait(u32),
    Sound,
    Microphone,
}

/// The signs: what they do, the icon, the key.
const SIGNS: [(Sign, &str, u16); 8] = [
    (Sign::Mode(Mode::Region), "\u{E7A8}", 0x52), // R
    (Sign::Mode(Mode::Free), "\u{EE56}", 0x46),   // F
    (Sign::Mode(Mode::Text), "\u{E8D2}", 0x54),   // T
    (Sign::Mode(Mode::Ruler), "\u{ECC6}", 0x4D),  // M
    (Sign::Mode(Mode::Film), "\u{E714}", 0x56),   // V
    (Sign::Wait(3), "3 s", 0x33),
    (Sign::Wait(5), "5 s", 0x35),
    (Sign::Wait(10), "10 s", 0x31),
];

/// Where the signs are on a screen so wide; without those of other modes.
fn signs(w: f32, mode: Mode) -> Vec<(Sign, &'static str, Rect)> {
    let mut v: Vec<(Sign, &str)> = SIGNS.iter().map(|s| (s.0, s.1)).collect();
    if mode == Mode::Film {
        v.truncate(5);
        v.push((Sign::Sound, "\u{E767}"));
        v.push((Sign::Microphone, "\u{E720}"));
    }
    let gap = |i: usize| if i == 5 { 14.0 } else { 4.0 };
    let all: f32 = (0..v.len()).map(|i| 38.0 + gap(i)).sum();
    let mut x = (w - all) / 2.0;
    let mut out = Vec::new();
    for (i, (s, g)) in v.into_iter().enumerate() {
        x += gap(i);
        out.push((s, g, Rect::new(x, 30.0, 38.0, 34.0)));
        x += 38.0;
    }
    out
}

/// Makes everything outside of a shape (its corners in pixels) white and see-through.
fn cut(p: &mut Bgra, shape: &[(f32, f32)]) {
    let w = p.width as usize;
    for y in 0..p.height as usize {
        let at = y as f32 + 0.5;
        // Where the line through this row crosses the shape's outline.
        let mut x: Vec<f32> = (0..shape.len())
            .filter_map(|i| {
                let (a, b) = (shape[i], shape[(i + 1) % shape.len()]);
                ((a.1 <= at) != (b.1 <= at)).then(|| a.0 + (at - a.1) / (b.1 - a.1) * (b.0 - a.0))
            })
            .collect();
        x.sort_by(f32::total_cmp);
        let row = &mut p.data[y * w * 4..(y + 1) * w * 4];
        let mut crossed = 0;
        for (i, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            while x.get(crossed).is_some_and(|x| *x <= i as f32 + 0.5) {
                crossed += 1;
            }
            if crossed % 2 == 0 {
                *px = [0; 4];
            }
        }
    }
}

/// The same on white, for the clipboard.
fn on_white(p: &Bgra) -> Bgra {
    let mut p = p.clone();
    for px in p.data.as_chunks_mut::<4>().0 {
        if px[3] == 0 {
            *px = [255; 4];
        }
    }
    p
}

/// How far what has about the color of a pixel goes: left, top, right and bottom (after the
/// last one).
fn reach(p: &Bgra, x: usize, y: usize) -> (usize, usize, usize, usize) {
    let w = p.width as usize;
    let at = |x: usize, y: usize| &p.data[(y * w + x) * 4..][..3];
    let here = at(x, y);
    let same = |x: usize, y: usize| {
        let d = here.iter().zip(at(x, y));
        d.map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0) < 20
    };
    let left = (0..x).rev().take_while(|x| same(*x, y)).count();
    let up = (0..y).rev().take_while(|y| same(x, *y)).count();
    let right = (x + 1..w).take_while(|x| same(*x, y)).count();
    let down = (y + 1..p.height as usize)
        .take_while(|y| same(x, *y))
        .count();
    (x - left, y - up, x + right + 1, y + down + 1)
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

pub struct Snip {
    mailbox: Mailbox,
    renderer: Renderer,
    hint: TextStyle,
    size_label: TextStyle,
    glyph: TextStyle,
    surface: Option<Surface>,
    reply_to: Option<Win>,
    monitor: PxRect,
    /// The frozen screen: pixels and the image drawn from them.
    shot: Option<(Bgra, Image)>,
    /// Visible windows on this monitor, topmost first, in DIPs relative to it.
    windows: Vec<(Hwnd, Rect)>,
    mode: Mode,
    /// The shape drawn so far ([`Mode::Free`]), DIPs.
    outline: Vec<(f32, f32)>,
    /// What was measured, until the next.
    measured: Option<Rect>,
    over: Option<Sign>,
    /// With what the PC plays, with the microphone.
    film: (bool, bool),
    /// Drag start and current point, DIPs.
    drag: Option<((f32, f32), (f32, f32))>,
    cursor: (f32, f32),
    visible: bool,
    /// Device pixels per DIP of the monitor shown.
    dpi_scale: f32,
}

/// What a sign is for.
fn about(s: Sign) -> &'static str {
    match s {
        Sign::Mode(Mode::Region | Mode::Everything) => "A part, a window or the whole screen (R)",
        Sign::Mode(Mode::Free) => "A part of any shape (F)",
        Sign::Mode(Mode::Text) => "Copy the words in a part (T, or Win+Shift+T)",
        Sign::Mode(Mode::Ruler) => "Measure (M)",
        Sign::Mode(Mode::Film) => "Record the screen (V, or Win+Shift+R; Win+Alt+R at once)",
        Sign::Wait(3) => "Again in 3 seconds, after you opened a menu (3)",
        Sign::Wait(5) => "Again in 5 seconds (5)",
        Sign::Wait(_) => "Again in 10 seconds (1)",
        Sign::Sound => "Record what the PC plays",
        Sign::Microphone => "Record the microphone",
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn norm(a: (f32, f32), b: (f32, f32)) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

/// The frozen screen with the image drawn from it, for a monitor at `d` DPI.
fn shot(r: &Renderer, px: Bgra, d: u32) -> crow_render::Result<(Bgra, Image)> {
    let (width, height) = (px.width, px.height);
    // The pixels (15 MB of them at 2560 x 1440) are lent, not copied.
    let pixels = Pixels {
        width,
        height,
        data: px.data,
    };
    let image = r.image_from_pixels(&pixels, d as f32)?;
    let px = Bgra {
        width,
        height,
        data: pixels.data,
    };
    Ok((px, image))
}

/// Copies the part of `src` inside `r` (pixels, clamped).
fn crop(src: &Bgra, r: PxRect) -> Option<Bgra> {
    let l = r.left.clamp(0, src.width as i32) as usize;
    let t = r.top.clamp(0, src.height as i32) as usize;
    let rr = r.right.clamp(0, src.width as i32) as usize;
    let b = r.bottom.clamp(0, src.height as i32) as usize;
    if rr <= l || b <= t {
        return None;
    }
    let stride = src.width as usize * 4;
    let mut data = Vec::with_capacity((rr - l) * (b - t) * 4);
    for y in t..b {
        data.extend_from_slice(&src.data[y * stride + l * 4..y * stride + rr * 4]);
    }
    Some(Bgra {
        width: (rr - l) as u32,
        height: (b - t) as u32,
        data,
    })
}

/// All of what the displays show.
fn all_displays() -> PxRect {
    let all = monitor::all().into_iter().map(|(m, _)| m.monitor);
    all.reduce(|a, b| PxRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
    .unwrap_or_default()
}

/// `Pictures\Screenshots`.
fn screenshots() -> Option<std::path::PathBuf> {
    let pictures = crow_win32::files::known_folder(crow_win32::files::Known::Pictures)?;
    Some(std::path::PathBuf::from(pictures).join("Screenshots"))
}

/// `<dir>\Screenshot 2026-12-07 172233.png` (a number added if it exists), the folder made if
/// need be.
fn screenshot_path(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let t = crow_win32::clock::now();
    let stem = format!(
        "Screenshot {:04}-{:02}-{:02} {:02}{:02}{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    );
    let mut p = dir.join(format!("{stem}.png"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}).png"));
        n += 1;
    }
    Some(p)
}

/// Puts the picture saved at `from` into `dir` under a name of its own, and takes the one at
/// `from` away; where it is now.
fn move_into(from: &std::path::Path, dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let to = screenshot_path(dir);
    let moved = to.filter(|to| {
        let copied = std::fs::copy(from, to).is_ok();
        if !copied {
            let _ = std::fs::remove_file(to);
        }
        copied
    });
    let _ = std::fs::remove_file(from);
    moved
}

/// What is done after a picture was saved at `path` (or not): the card, and the dock told.
fn saved(path: Option<&std::path::Path>, monitor: PxRect, reply_to: Option<Win>) {
    let card = path.is_some_and(|p| {
        Settings::load().shot_card
            && helper(&format!("--shot \"{}\" {}", p.display(), numbers(monitor)))
    });
    if let Some(to) = reply_to {
        let saved = usize::from(path.is_some());
        to.post(SAVED, if card { SILENT } else { saved }, 0);
    }
}

impl Snip {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            hint: r.text_style(FONT, 12.5, N, Align::Center)?,
            size_label: r.text_style(FONT, 11.5, S, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            reply_to: None,
            monitor: PxRect::default(),
            shot: None,
            windows: Vec::new(),
            mode: Mode::Region,
            outline: Vec::new(),
            measured: None,
            over: None,
            film: (true, false),
            drag: None,
            cursor: (0.0, 0.0),
            visible: false,
            dpi_scale: 1.0,
        })
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        if req.mode == Mode::Everything && self.visible {
            return;
        }
        win.kill_timer(T_AGAIN);
        self.reply_to = Some(req.reply_to);
        self.monitor = req.monitor;
        if req.mode == Mode::Everything {
            match crow_win32::capture::screen(all_displays()) {
                Some(px) => self.keep(win, &px, &px),
                None => eprintln!("screenshot: capture failed"),
            }
            return;
        }
        self.mode = req.mode;
        let s = Settings::load();
        self.film = (s.film_sound, s.film_microphone);
        self.freeze(win);
    }

    /// Takes the picture and shows it.
    fn freeze(&mut self, win: Win) {
        // The picture is taken before the overlay appears.
        let Some(px) = crow_win32::capture::screen(self.monitor) else {
            eprintln!("screenshot: capture failed");
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
            return;
        };
        win.place(self.monitor, true);
        let d = win.dpi();
        let Ok(shot) = shot(&self.renderer, px, d) else {
            eprintln!("screenshot: could not make the picture");
            return;
        };
        self.shot = Some(shot);
        // Windows to offer under the cursor: visible bounds, topmost first, on this monitor.
        let m = self.monitor;
        self.windows = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| {
                crow_win32::toplevel::eligibility(*h) == crow_win32::toplevel::Eligibility::Listed
                    && !h.is_minimized()
            })
            .filter_map(|h| Some((h, crow_win32::dwm::frame_bounds(h)?)))
            .filter(|(_, r)| {
                r.right > m.left && r.left < m.right && r.bottom > m.top && r.top < m.bottom
            })
            .map(|(h, r)| {
                let x = dpi::to_dips(r.left.max(m.left) - m.left, d);
                let y = dpi::to_dips(r.top.max(m.top) - m.top, d);
                let rr = dpi::to_dips(r.right.min(m.right) - m.left, d);
                let b = dpi::to_dips(r.bottom.min(m.bottom) - m.top, d);
                (h, Rect::new(x, y, rr - x, b - y))
            })
            .collect();
        self.dpi_scale = d as f32 / 96.0;
        self.forget();
        if let Some((x, y)) = monitor::cursor() {
            let (x, y) = (x - m.left, y - m.top);
            self.cursor = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        }
        self.visible = true;
        if self.surface.is_none() {
            // In software: a frame takes 4 ms at 2560 x 1440, and the graphics driver, once
            // loaded, would keep 50 MB and 20 threads in the dock for good.
            self.surface = Some(Surface::new(win, Backend::Software));
        }
        if !win.show_and_activate() {
            eprintln!("screenshot: activation refused");
        }
        win.invalidate();
    }

    /// Nothing is chosen yet.
    fn forget(&mut self) {
        self.drag = None;
        self.outline.clear();
        self.measured = None;
        self.over = None;
    }

    fn close(&mut self, win: Win, notify: bool) {
        if !self.visible {
            return;
        }
        self.visible = false;
        win.release_capture();
        win.set_visible(false);
        self.shot = None;
        self.surface = None;
        self.windows.clear();
        self.forget();
        if notify && let Some(to) = self.reply_to {
            to.post(CLOSED, 0, 0);
        }
    }

    fn size(&self, win: Win) -> (f32, f32) {
        let d = win.dpi();
        (
            dpi::to_dips(self.monitor.width(), d),
            dpi::to_dips(self.monitor.height(), d),
        )
    }

    /// The window under the cursor (topmost first).
    fn window_at(&self, x: f32, y: f32) -> Option<(Hwnd, Rect)> {
        let v = self.windows.iter().copied();
        v.into_iter().find(|(_, r)| r.contains(x, y))
    }

    /// The part that will be taken, which stays bright: the drag, or the window under the cursor.
    fn focus(&self) -> Option<Rect> {
        match self.mode {
            Mode::Free => return None,
            Mode::Ruler if self.drag.is_none() => return self.measured,
            _ => {}
        }
        match self.drag {
            Some((a, b)) => Some(norm(a, b)),
            None if self.over.is_some() => None,
            None => self.window_at(self.cursor.0, self.cursor.1).map(|(_, r)| r),
        }
    }

    /// Copies and saves the part of the frozen screen in `r` (DIPs), then closes. In other
    /// modes: reads or films it.
    fn take(&mut self, win: Win, r: Rect) {
        let d = win.dpi();
        let pr = PxRect {
            left: dpi::to_px(r.x, d),
            top: dpi::to_px(r.y, d),
            right: dpi::to_px(r.right(), d),
            bottom: dpi::to_px(r.bottom(), d),
        };
        if self.mode == Mode::Film {
            let m = self.monitor;
            let whole = pr.width() >= m.width() && pr.height() >= m.height();
            let what = if whole { "display" } else { "part" };
            let at = PxRect {
                left: pr.left.max(0) + m.left,
                top: pr.top.max(0) + m.top,
                right: pr.right.min(m.width()) + m.left,
                bottom: pr.bottom.min(m.height()) + m.top,
            };
            self.close(win, true);
            helper(&film_args(what, &numbers(at), false));
            return;
        }
        let Some(mut part) = self.shot.as_ref().and_then(|(px, _)| crop(px, pr)) else {
            self.close(win, true);
            return;
        };
        if self.mode == Mode::Text {
            let path = std::env::temp_dir().join(format!(
                "crowshell-text-{}.png",
                crow_win32::procs::uptime_ms()
            ));
            let saved = self.save_png(&part, &path);
            self.close(win, true);
            if saved {
                let m = numbers(self.monitor);
                helper(&format!("--text \"{}\" {m}", path.display()));
            }
            return;
        }
        let mut plain = &part;
        let flat;
        if self.mode == Mode::Free {
            let k = self.dpi_scale;
            let (ox, oy) = (pr.left.max(0) as f32, pr.top.max(0) as f32);
            let shape: Vec<(f32, f32)> = self
                .outline
                .iter()
                .map(|(x, y)| (x * k - ox, y * k - oy))
                .collect();
            cut(&mut part, &shape);
            flat = on_white(&part);
            plain = &flat;
        }
        self.keep(win, &part, plain);
    }

    /// Saves a picture and copies it (as `plain`, where nothing is see-through).
    fn keep(&mut self, win: Win, part: &Bgra, plain: &Bgra) {
        let m = self.monitor;
        let dib = crow_win32::capture::to_dib(plain);
        if let Err(e) = crow_win32::clipboard::set_dib(win, &dib) {
            eprintln!("screenshot: not copied: {e}");
        }
        let dir = screenshots();
        // Pictures on a share (or a stick): Windows may not answer about it for 20 s and more,
        // which the dock must not wait for. Saved beside it first, moved there on a thread.
        if let Some(dir) = dir
            .clone()
            .filter(|d| !crow_win32::files::is_on_fixed_drive(&d.to_string_lossy()))
        {
            let temp = std::env::temp_dir().join(format!(
                "crowshell-shot-{}.png",
                crow_win32::procs::uptime_ms()
            ));
            let written = self.save_png(part, &temp);
            self.close(win, false);
            let to = self.reply_to;
            let spawned = std::thread::Builder::new()
                .name("screenshot".into())
                .spawn(move || {
                    let _com = crow_win32::com::init_sta();
                    let path = match written {
                        true => move_into(&temp, &dir),
                        false => {
                            let _ = std::fs::remove_file(&temp);
                            None
                        }
                    };
                    saved(path.as_deref(), m, to);
                });
            if let Err(e) = spawned {
                eprintln!("screenshot: not saved: {e}");
            }
            return;
        }
        let path = dir
            .and_then(|d| screenshot_path(&d))
            .filter(|p| self.save_png(part, p));
        self.close(win, false);
        saved(path.as_deref(), m, self.reply_to);
    }

    fn film_window(&mut self, win: Win, h: Hwnd) {
        self.close(win, true);
        helper(&film_args("window", &h.to_param().to_string(), false));
    }

    /// The pixel under the cursor.
    fn pixel(&self) -> Option<(usize, usize)> {
        let (px, _) = self.shot.as_ref()?;
        let (x, y) = self.cursor;
        let k = self.dpi_scale;
        let (x, y) = ((x * k) as usize, (y * k) as usize);
        (x < px.width as usize && y < px.height as usize).then_some((x, y))
    }

    fn do_sign(&mut self, win: Win, s: Sign) {
        match s {
            Sign::Mode(m) => {
                self.mode = m;
                self.forget();
            }
            Sign::Wait(seconds) => {
                self.close(win, false);
                if let Some(to) = self.reply_to {
                    to.post(SAVED, WAIT, seconds as isize);
                }
                win.set_timer(T_AGAIN, seconds * 1000);
                return;
            }
            Sign::Sound | Sign::Microphone => {
                let (sound, microphone) = &mut self.film;
                let on = if s == Sign::Sound { sound } else { microphone };
                *on = !*on;
                let mut settings = Settings::load();
                (settings.film_sound, settings.film_microphone) = self.film;
                if let Err(e) = settings.save() {
                    eprintln!("settings not saved: {e}");
                }
            }
        }
        win.invalidate();
    }

    fn save_png(&self, part: &Bgra, path: &std::path::Path) -> bool {
        let pixels = Pixels {
            width: part.width,
            height: part.height,
            data: part.data.clone(),
        };
        let Ok(img) = self.renderer.image_from_pixels(&pixels, 96.0) else {
            return false;
        };
        let (w, h) = (part.width, part.height);
        let r = self
            .renderer
            .snapshot(w, h, 96, &path.to_string_lossy(), |c| {
                c.image(&img, Rect::new(0.0, 0.0, w as f32, h as f32), 1.0);
            });
        if let Err(e) = &r {
            eprintln!("screenshot: not saved: {e}");
        }
        r.is_ok()
    }

    fn paint(&mut self, win: Win) {
        let size = self.size(win);
        let Some(mut surface) = self.surface.take() else {
            win.paint(|| ());
            return;
        };
        let r = win.paint(|| surface.draw(&self.renderer, |c| self.draw(c, size)));
        self.surface = Some(surface);
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("screenshot draw failed: {e}"),
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let full = Rect::new(0.0, 0.0, w, h);
        if let Some((_, img)) = &self.shot {
            c.image(img, full, 1.0);
        }
        let dim = Color::rgba(0, 0, 0, 0.45);
        match self.focus() {
            // Colors as they are.
            None if self.mode == Mode::Ruler => {}
            None if self.mode == Mode::Free && self.outline.len() > 1 => {
                c.fill_rect(full, dim.with_alpha(0.25));
                c.polyline(&self.outline, ACCENT, 2.0);
            }
            Some(r) if r.w >= 1.0 && r.h >= 1.0 => {
                c.fill_rect(Rect::new(0.0, 0.0, w, r.y), dim);
                c.fill_rect(Rect::new(0.0, r.bottom(), w, h - r.bottom()), dim);
                c.fill_rect(Rect::new(0.0, r.y, r.x, r.h), dim);
                c.fill_rect(Rect::new(r.right(), r.y, w - r.right(), r.h), dim);
                c.stroke_round_rect(r.inset(-1.0, -1.0), 2.0, ACCENT, 2.0);
                if self.drag.is_some() || self.measured.is_some() {
                    let label = format!("{:.0} × {:.0}", r.w * self.scale(), r.h * self.scale());
                    let lw = 96.0;
                    let ly = if r.bottom() + 34.0 < h {
                        r.bottom() + 8.0
                    } else {
                        r.y - 32.0
                    };
                    let chip = Rect::new(r.x, ly.max(4.0), lw, 24.0);
                    c.fill_round_rect(chip, 12.0, MENU);
                    c.text(&utf16(&label), &self.size_label, chip, TEXT);
                }
            }
            _ => c.fill_rect(full, dim),
        }
        if self.drag.is_none() && self.over.is_none() {
            match self.mode {
                Mode::Ruler if self.measured.is_none() => self.draw_ruler(c, size),
                _ => {}
            }
        }
        // The signs and the hint, top center.
        if self.drag.is_none() {
            self.draw_signs(c, w);
            let text = match self.over {
                Some(s) => about(s),
                None => match self.mode {
                    Mode::Region | Mode::Everything => {
                        "Drag to select  ·  Click a window  ·  Enter for the whole screen  ·  Esc to cancel"
                    }
                    Mode::Free => "Draw around what you want  ·  Esc to cancel",
                    Mode::Text => {
                        "Drag over words to copy them  ·  Click a window  ·  Esc to cancel"
                    }
                    Mode::Ruler => "Point at something, or drag to measure  ·  Esc to cancel",
                    Mode::Film => {
                        "Record: drag over a part  ·  Click a window  ·  Enter for the whole screen  ·  Esc to cancel"
                    }
                },
            };
            let tw = self.renderer.measure(&utf16(text), &self.hint) + 40.0;
            let chip = Rect::new((w - tw) / 2.0, 80.0, tw, 40.0);
            c.shadow(chip, 20.0, 4.0, 16.0, Color::rgba(0, 0, 0, 0.4));
            c.fill_round_rect(chip, 20.0, MENU);
            c.stroke_round_rect(chip.inset(0.5, 0.5), 19.5, BORDER, 1.0);
            c.text(&utf16(text), &self.hint, chip, TEXT);
        }
    }

    fn draw_signs(&self, c: &mut Canvas<'_>, w: f32) {
        let signs = signs(w, self.mode);
        let (Some(first), Some(last)) = (signs.first(), signs.last()) else {
            return;
        };
        let bar = Rect::new(
            first.2.x - 7.0,
            24.0,
            last.2.right() - first.2.x + 14.0,
            46.0,
        );
        c.shadow(bar, 14.0, 4.0, 16.0, Color::rgba(0, 0, 0, 0.4));
        c.fill_round_rect(bar, 14.0, MENU);
        c.stroke_round_rect(bar.inset(0.5, 0.5), 13.5, BORDER, 1.0);
        for (s, g, r) in signs {
            let on = match s {
                Sign::Mode(m) => m == self.mode,
                Sign::Sound => self.film.0,
                Sign::Microphone => self.film.1,
                Sign::Wait(_) => false,
            };
            if on {
                c.fill_round_rect(r, 8.0, ACCENT.with_alpha(0.8));
            } else if self.over == Some(s) {
                c.fill_round_rect(r, 8.0, Color::rgba(255, 255, 255, 0.12));
            }
            let style = match s {
                Sign::Wait(_) => &self.size_label,
                _ => &self.glyph,
            };
            c.text(&utf16(g), style, r, TEXT);
        }
    }

    /// How far it is from the cursor to where the color changes.
    fn draw_ruler(&self, c: &mut Canvas<'_>, (w, h): (f32, f32)) {
        let (Some((x, y)), Some((px, _))) = (self.pixel(), &self.shot) else {
            return;
        };
        let (l, t, r, b) = reach(px, x, y);
        let k = self.dpi_scale;
        let (cx, cy) = self.cursor;
        let to = |v: usize| v as f32 / k;
        for (from, to) in [
            ((to(l), cy), (to(r), cy)),
            ((cx, to(t)), (cx, to(b))),
            ((to(l), cy - 6.0), (to(l), cy + 6.0)),
            ((to(r), cy - 6.0), (to(r), cy + 6.0)),
            ((cx - 6.0, to(t)), (cx + 6.0, to(t))),
            ((cx - 6.0, to(b)), (cx + 6.0, to(b))),
        ] {
            c.line(from, to, Color::rgba(0, 0, 0, 0.5), 3.0);
            c.line(from, to, Color::rgba(255, 69, 58, 1.0), 1.0);
        }
        let label = format!("{} × {}", r - l, b - t);
        let x = if cx + 130.0 < w {
            cx + 14.0
        } else {
            cx - 114.0
        };
        let y = if cy + 50.0 < h { cy + 14.0 } else { cy - 38.0 };
        let chip = Rect::new(x, y, 100.0, 24.0);
        c.fill_round_rect(chip, 12.0, MENU);
        c.text(&utf16(&label), &self.size_label, chip, TEXT);
    }

    fn sign_at(&self, win: Win, p: (f32, f32)) -> Option<Sign> {
        if self.drag.is_some() {
            return None;
        }
        let (w, _) = self.size(win);
        let v = signs(w, self.mode);
        v.into_iter()
            .find(|(_, _, r)| r.contains(p.0, p.1))
            .map(|(s, _, _)| s)
    }

    /// The mouse was let go after a drag from `a` to `p`.
    fn dragged(&mut self, win: Win, a: (f32, f32), p: (f32, f32)) {
        let r = norm(a, p);
        let large = r.w >= 4.0 && r.h >= 4.0;
        match self.mode {
            Mode::Ruler => self.measured = (r.w >= 1.0 || r.h >= 1.0).then_some(r),
            Mode::Free => {
                let x = |f: fn(f32, f32) -> f32, from| {
                    self.outline.iter().fold(from, |v: f32, p| f(v, p.0))
                };
                let y = |f: fn(f32, f32) -> f32, from| {
                    self.outline.iter().fold(from, |v: f32, p| f(v, p.1))
                };
                let (l, t) = (x(f32::min, f32::MAX), y(f32::min, f32::MAX));
                let around = Rect::new(l, t, x(f32::max, 0.0) - l, y(f32::max, 0.0) - t);
                if self.outline.len() > 2 && around.w >= 4.0 && around.h >= 4.0 {
                    return self.take(win, around);
                }
                self.outline.clear();
            }
            _ if large => return self.take(win, r),
            _ => match self.window_at(p.0, p.1) {
                Some((h, _)) if self.mode == Mode::Film => return self.film_window(win, h),
                Some((_, r)) => return self.take(win, r),
                None => {}
            },
        }
        win.invalidate();
    }

    fn key(&mut self, win: Win, k: u16) {
        if k == VK_ESCAPE.0 {
            return self.close(win, true);
        }
        if k == VK_RETURN.0 {
            if matches!(self.mode, Mode::Region | Mode::Text | Mode::Film) {
                let (w, h) = self.size(win);
                self.take(win, Rect::new(0.0, 0.0, w, h));
            }
            return;
        }
        let step = match k {
            _ if self.mode != Mode::Ruler => None,
            k if k == VK_LEFT.0 => Some((-1.0, 0.0)),
            k if k == VK_RIGHT.0 => Some((1.0, 0.0)),
            k if k == VK_UP.0 => Some((0.0, -1.0)),
            k if k == VK_DOWN.0 => Some((0.0, 1.0)),
            _ => None,
        };
        if let Some((dx, dy)) = step {
            let px = 1.0 / self.dpi_scale;
            self.cursor.0 += dx * px;
            self.cursor.1 += dy * px;
            return win.invalidate();
        }
        if let Some(s) = SIGNS.iter().find(|s| s.2 == k) {
            self.do_sign(win, s.0);
        }
    }

    /// Picture pixels per DIP (the picture is the monitor at its own scale).
    fn scale(&self) -> f32 {
        self.dpi_scale
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }
}

impl WindowHandler for Snip {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => {
                self.close(win, true);
                Some(0)
            }
            SHOW => {
                self.show(win);
                Some(0)
            }
            WM_TIMER if m.wparam == T_AGAIN => {
                win.kill_timer(T_AGAIN);
                if !self.visible {
                    self.freeze(win);
                }
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.close(win, true);
                }
                None
            }
            WM_KEYDOWN => {
                self.key(win, m.vkey());
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let p = Self::point(win, &m);
                if let Some(s) = self.sign_at(win, p) {
                    self.do_sign(win, s);
                    return Some(0);
                }
                self.forget();
                self.cursor = p;
                self.drag = Some((p, p));
                self.outline.push(p);
                win.set_capture();
                Some(0)
            }
            WM_MOUSEMOVE => {
                let p = Self::point(win, &m);
                let before = (self.focus(), self.over);
                self.cursor = p;
                self.over = self.sign_at(win, p);
                if let Some((a, _)) = self.drag {
                    self.drag = Some((a, p));
                    self.outline.push(p);
                }
                let follows = match self.mode {
                    Mode::Ruler => true,
                    Mode::Free => self.drag.is_some(),
                    _ => false,
                };
                if follows || (self.focus(), self.over) != before {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                win.release_capture();
                let p = Self::point(win, &m);
                let Some((a, _)) = self.drag.take() else {
                    return Some(0);
                };
                self.dragged(win, a, p);
                Some(0)
            }
            WM_RBUTTONUP => {
                self.close(win, true);
                Some(0)
            }
            _ => None,
        }
    }
}

/// The overlay in one of its modes over a made-up screen (nothing of the real one is seen).
fn snapshot_mode(path: &str, mode: &str) -> crow_win32::Result<()> {
    let (w, h) = (1280u32, 720u32);
    let mut s = Snip::new(Default::default())?;
    let px = s.renderer.pixels(w, h, 96, |c| {
        c.clear(Color::rgba(52, 84, 120, 1.0));
        let page = Rect::new(240.0, 160.0, 700.0, 440.0);
        c.fill_rect(page, Color::rgba(240, 240, 244, 1.0));
        c.fill_rect(
            Rect::new(300.0, 220.0, 260.0, 120.0),
            Color::rgba(255, 159, 10, 1.0),
        );
    })?;
    let px = Bgra {
        width: px.width,
        height: px.height,
        data: px.data,
    };
    s.shot = Some(shot(&s.renderer, px, 96)?);
    s.monitor = PxRect {
        left: 0,
        top: 0,
        right: w as i32,
        bottom: h as i32,
    };
    s.cursor = (400.0, 300.0);
    s.mode = match mode {
        "ruler" => Mode::Ruler,
        "film" => Mode::Film,
        "free" => Mode::Free,
        "text" => Mode::Text,
        _ => Mode::Region,
    };
    let size = (w as f32, h as f32);
    s.renderer.snapshot(w, h, 96, path, |c| s.draw(c, size))
}

/// Captures a monitor (the secondary one when there is one, so a check never covers the
/// user's main screen), draws the overlay with a region selected, and also writes that
/// region as `<path>-region.png` through the same save code as a real capture.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    if let Ok(mode) = std::env::var("CROWSHELL_SNAPSHOT_MODE") {
        return snapshot_mode(path, &mode);
    }
    let m = crow_win32::monitor::secondary()
        .or_else(crow_win32::monitor::primary)
        .ok_or_else(crow_win32::Error::empty)?;
    let mut s = Snip::new(Default::default())?;
    s.monitor = m.monitor;
    let px = crow_win32::capture::screen(m.monitor).ok_or_else(crow_win32::Error::empty)?;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    s.shot = Some(shot(&s.renderer, px, d)?);
    s.dpi_scale = d as f32 / 96.0;
    let size = (
        dpi::to_dips(m.monitor.width(), d),
        dpi::to_dips(m.monitor.height(), d),
    );
    let sel = Rect::new(size.0 * 0.25, size.1 * 0.25, size.0 * 0.4, size.1 * 0.35);
    s.drag = Some(((sel.x, sel.y), (sel.right(), sel.bottom())));
    let (w, h) = (m.monitor.width() as u32, m.monitor.height() as u32);
    s.renderer.snapshot(w, h, d, path, |c| s.draw(c, size))?;
    let pr = PxRect {
        left: dpi::to_px(sel.x, d),
        top: dpi::to_px(sel.y, d),
        right: dpi::to_px(sel.right(), d),
        bottom: dpi::to_px(sel.bottom(), d),
    };
    if let Some(part) = s.shot.as_ref().and_then(|(p, _)| crop(p, pr)) {
        let region = format!("{}-region.png", path.trim_end_matches(".png"));
        let pixels = Pixels {
            width: part.width,
            height: part.height,
            data: part.data,
        };
        let img = s.renderer.image_from_pixels(&pixels, 96.0)?;
        let (pw, ph) = (pixels.width, pixels.height);
        s.renderer.snapshot(pw, ph, 96, &region, |c| {
            c.image(&img, Rect::new(0.0, 0.0, pw as f32, ph as f32), 1.0);
        })?;
        println!("screenshot region {region} ({pw} x {ph})");
    }
    println!("screenshot snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture saved beside a far Pictures folder is moved into it, under a name of its own.
    #[test]
    fn a_screenshot_is_moved_into_its_folder() {
        let base = std::env::temp_dir().join(format!("crow-snip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let from = base.join("shot.png");
        let dir = base.join("far").join("Screenshots");
        std::fs::write(&from, b"one").unwrap();
        let a = move_into(&from, &dir).unwrap();
        assert!(a.starts_with(&dir), "{a:?}");
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("Screenshot ") && name.ends_with(".png"),
            "{name}"
        );
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert!(!from.exists());
        std::fs::write(&from, b"two").unwrap();
        let b = move_into(&from, &dir).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
        // Nothing to move: nothing is left behind either.
        assert_eq!(move_into(&from, &dir), None);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn gray(width: u32, height: u32, f: impl Fn(u32, u32) -> u8) -> Bgra {
        let mut data = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let v = f(x, y);
                data.extend([v, v, v, 255]);
            }
        }
        Bgra {
            width,
            height,
            data,
        }
    }

    #[test]
    fn cuts_and_measures() {
        let mut p = gray(10, 10, |_, _| 9);
        cut(&mut p, &[(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0)]);
        let at = |p: &Bgra, x: usize, y: usize| p.data[(y * 10 + x) * 4 + 3];
        assert_eq!((at(&p, 1, 5), at(&p, 2, 5), at(&p, 7, 5)), (0, 255, 255));
        assert_eq!((at(&p, 8, 5), at(&p, 5, 1), at(&p, 5, 8)), (0, 0, 0));
        assert_eq!(on_white(&p).data[0], 255);
        let p = gray(20, 10, |x, y| {
            let inside = (4..15).contains(&x) && (3..7).contains(&y);
            if inside { 200 } else { 10 }
        });
        assert_eq!(reach(&p, 8, 5), (4, 3, 15, 7));
    }

    #[test]
    fn signs_fit() {
        for mode in [Mode::Region, Mode::Film] {
            let v = signs(1280.0, mode);
            assert!(v.windows(2).all(|p| p[0].2.right() <= p[1].2.x));
            assert!(v[0].2.x > 200.0 && v[v.len() - 1].2.right() < 1080.0);
        }
        assert!(SIGNS.iter().all(|s| !about(s.0).is_empty()));
    }
}
