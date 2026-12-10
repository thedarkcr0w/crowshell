//! Aero Peek: one window in its place, or the desktop, with every other window turned into a
//! sheet of glass. Nothing is done to the windows themselves: two click-through overlays cover
//! the displays. The lower one shows the desktop as it is (wallpaper, icons, gadgets: live DWM
//! thumbnails), the upper one the sheets of glass and the window peeked at. The dock and its
//! previews stay above both. They exist only while peeking.
//! <https://learn.microsoft.com/en-us/windows/win32/dwm/thumbnail-ovw>

use std::time::{Duration, Instant};

use crow_render::{Canvas, Color, LayeredSurface, Rect, Renderer};
use crow_win32::dwm::{self, Thumbnail};
use crow_win32::toplevel::{self, Eligibility};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, monitor,
};

const CLASS: &str = "CrowShell.Peek";
const FADE: Duration = Duration::from_millis(140);
/// The windows the desktop is made of; what is in none of these classes is an app's.
const DESKTOP: [&str; 5] = [
    "CrowShell.Wallpaper",
    "Progman",
    "WorkerW",
    "CrowShell.Desktop",
    "CrowShell.Gadget",
];

struct Passive;

impl WindowHandler for Passive {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id == crow_win32::msg::WM_PAINT {
            win.paint(|| ());
            return Some(0);
        }
        None
    }
}

struct Overlay {
    window: Window,
    surface: LayeredSurface,
    thumbs: Vec<(Thumbnail, PxRect)>,
}

impl Overlay {
    fn new(class: &WindowClass) -> crow_win32::Result<Self> {
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Overlay,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(class, &opts, Box::new(Passive))?;
        Ok(Self {
            surface: LayeredSurface::new(window.win()),
            window,
            thumbs: Vec::new(),
        })
    }

    /// A live picture of `source` at `at`, in the window's own pixels.
    fn thumb(&mut self, source: Hwnd, at: PxRect) {
        if let Ok(t) = Thumbnail::register(self.window.win().hwnd(), source) {
            self.thumbs.push((t, at));
        }
    }

    fn set_opacity(&mut self, alpha: u8) {
        self.surface.set_presentation(alpha, 0);
        let _ = self.surface.present();
        for (t, at) in &self.thumbs {
            let _ = t.place_faded(*at, alpha);
        }
    }
}

pub struct Peek {
    /// The window shown; `None` is the desktop.
    target: Option<Hwnd>,
    below: Overlay,
    above: Overlay,
    renderer: Renderer,
    area: PxRect,
    since: Instant,
    _class: WindowClass, // declared last: dropped after the windows
}

/// The rectangle all displays are in.
fn all_displays() -> Option<PxRect> {
    monitor::all()
        .into_iter()
        .map(|(m, _)| m.monitor)
        .reduce(|a, b| PxRect {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
}

fn within(r: PxRect, area: PxRect) -> PxRect {
    PxRect {
        left: r.left - area.left,
        top: r.top - area.top,
        right: r.right - area.left,
        bottom: r.bottom - area.top,
    }
}

/// Where a thumbnail of `h` goes so that it looks like the window itself. DWM gives the
/// picture's size: with or without the invisible borders around a window.
fn place_of(h: Hwnd) -> Option<PxRect> {
    if h.is_minimized() {
        let (r, maximized) = h.restored_rect()?;
        if !maximized {
            return Some(r);
        }
        let mid = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        return monitor::containing(mid.0, mid.1).map(|m| m.work);
    }
    let window = h.rect()?;
    Some(dwm::frame_bounds(h).unwrap_or(window))
}

/// The apps' windows on the screen now, front first, without `but`.
fn sheets(but: Option<Hwnd>) -> Vec<PxRect> {
    toplevel::enumerate()
        .into_iter()
        .filter(|h| Some(*h) != but && !h.is_minimized())
        .filter(|h| toplevel::eligibility(*h) == Eligibility::Listed)
        .filter(|h| !DESKTOP.contains(&h.class_name().as_str()))
        .filter_map(|h| dwm::frame_bounds(h).or_else(|| h.rect()))
        .filter(|r| r.width() > 8 && r.height() > 8)
        .collect()
}

/// A sheet of glass where a window is.
fn draw_sheet(c: &mut Canvas<'_>, r: Rect) {
    let radius = 8.0;
    c.fill_round_rect(r, radius, Color::rgba(190, 215, 245, 0.05));
    c.fill_round_rect_vgradient(
        Rect::new(r.x, r.y, r.w, r.h.min(220.0)),
        radius,
        Color::rgba(255, 255, 255, 0.13),
        Color::rgba(255, 255, 255, 0.0),
    );
    c.stroke_round_rect(
        r.inset(0.5, 0.5),
        radius - 0.5,
        Color::rgba(0, 0, 0, 0.35),
        1.0,
    );
    c.stroke_round_rect(
        r.inset(1.5, 1.5),
        radius - 1.5,
        Color::rgba(255, 255, 255, 0.38),
        1.0,
    );
}

impl Peek {
    /// Covers the displays and shows `target`, or the desktop. The caller raises what stays
    /// above, then calls [`Peek::tick`] every few milliseconds until it says it is done.
    pub fn start(target: Option<Hwnd>) -> crow_win32::Result<Self> {
        let class = WindowClass::register(CLASS)?;
        let area = all_displays().ok_or_else(crow_win32::Error::empty)?;
        let mut p = Self {
            target,
            below: Overlay::new(&class)?,
            above: Overlay::new(&class)?,
            renderer: Renderer::new()?,
            area,
            since: Instant::now(),
            _class: class,
        };
        for h in toplevel::enumerate().into_iter().rev() {
            if h.is_visible()
                && !dwm::is_cloaked(h)
                && DESKTOP.contains(&h.class_name().as_str())
                && let Some(r) = h.rect()
            {
                p.below.thumb(h, within(r, area));
            }
        }
        p.below.surface.set_presentation(0, 0);
        p.below.surface.draw(&p.renderer, area, 96, |c| {
            c.clear(Color::rgba(0, 0, 0, 1.0))
        })?;
        p.show_target(0)?;
        p.below.set_opacity(0);
        for o in [&p.below, &p.above] {
            o.window.win().raise_topmost();
            o.window.win().set_visible(true);
        }
        Ok(p)
    }

    /// Shows another window instead, at once.
    pub fn switch(&mut self, target: Option<Hwnd>) {
        if target != self.target {
            self.target = target;
            if let Err(e) = self.show_target(255) {
                eprintln!("peek: {e}");
            }
        }
    }

    fn show_target(&mut self, alpha: u8) -> crow_render::Result<()> {
        let area = self.area;
        let sheets = sheets(self.target);
        let place = self.target.and_then(place_of).map(|r| within(r, area));
        // The new picture first, so nothing shows through between the two.
        let old = core::mem::take(&mut self.above.thumbs);
        if let (Some(h), Some(at)) = (self.target, place) {
            self.above.thumb(h, at);
        }
        self.above.surface.set_presentation(alpha, 0);
        self.above.surface.draw(&self.renderer, area, 96, |c| {
            // Back to front: a sheet in front lies over the others.
            for r in sheets.iter().rev() {
                let r = within(*r, area);
                draw_sheet(
                    c,
                    Rect::new(
                        r.left as f32,
                        r.top as f32,
                        r.width() as f32,
                        r.height() as f32,
                    ),
                );
            }
            if let Some(r) = place {
                let r = Rect::new(
                    r.left as f32,
                    r.top as f32,
                    r.width() as f32,
                    r.height() as f32,
                );
                c.shadow(r, 8.0, 10.0, 34.0, Color::rgba(0, 0, 0, 0.55));
            }
        })?;
        self.above.set_opacity(alpha);
        drop(old);
        Ok(())
    }

    /// One step of fading in; returns whether it is all there.
    pub fn tick(&mut self) -> bool {
        let t = self.since.elapsed().as_secs_f32() / FADE.as_secs_f32();
        let t = if crow_win32::access::animations() {
            t.min(1.0)
        } else {
            1.0
        };
        let alpha = (t * 255.0) as u8;
        self.below.set_opacity(alpha);
        self.above.set_opacity(alpha);
        t >= 1.0
    }
}

impl Drop for Peek {
    fn drop(&mut self) {
        for o in [&self.above, &self.below] {
            o.window.win().set_visible(false);
        }
    }
}

/// Renders the sheets of glass where the windows are now, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let area = monitor::primary()
        .ok_or_else(crow_win32::Error::empty)?
        .monitor;
    let sheets = sheets(None);
    let r = Renderer::new()?;
    r.snapshot(area.width() as u32, area.height() as u32, 96, path, |c| {
        c.clear(Color::rgba(40, 66, 96, 1.0));
        for s in sheets.iter().rev() {
            let s = within(*s, area);
            draw_sheet(
                c,
                Rect::new(
                    s.left as f32,
                    s.top as f32,
                    s.width() as f32,
                    s.height() as f32,
                ),
            );
        }
    })?;
    println!("peek snapshot {path}: {} windows", sheets.len());
    Ok(())
}
