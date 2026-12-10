//! Files' desktop mode (`crowshell-files --desktop`): the wallpaper and the desktop's icons on
//! a window that covers the main display and stays below every other window
//! (`WindowKind::Desktop`). It is the same app as the file browser: selection, open, rename,
//! delete with undo, cut/copy/paste, drag and drop and the shell menu all work on it.
//!
//! Without Explorer it is the whole desktop: [`walls`] show each display's wallpaper at the
//! very bottom, `crow_win32::desktop_host` gives wallpaper apps (Wallpaper Engine) the windows
//! they look for above those, and the icons are a layered window above both. With Explorer
//! the one opaque window covers Explorer's desktop instead.
//!
//! What it shows is the user's Desktop folder and the Public Desktop together, laid out in
//! columns from the top left, as Windows does. Opening a folder opens it in a Files window.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid> (FOLDERID_Desktop,
//!   FOLDERID_PublicDesktop)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-idesktopwallpaper>

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crow_render::{Image, Pixels, Renderer, kept};
use crow_win32::msg::{WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_PAINT, WM_SETTINGCHANGE};
use crow_win32::wallpaper::{self, Fit, Wallpaper};
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

use crate::listing::{self, Entry};

/// The window class of the desktop (one per session; the dock finds it by this).
pub const CLASS: &str = "CrowShell.Desktop";
/// The class of the wallpaper windows.
pub const WALL_CLASS: &str = "CrowShell.Wallpaper";
/// The Public Desktop (shared by every user), when it exists.
pub fn public_desktop() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("PUBLIC")?).join("Desktop");
    p.is_dir().then_some(p)
}

/// The user's Desktop and the Public Desktop, merged: folders first, then by name, each name
/// once (the user's own wins); and Windows' own items (Recycle Bin).
pub fn read(user: &Path, special: &[PathBuf]) -> std::io::Result<Vec<Entry>> {
    let mut all = listing::read(user, false)?;
    for p in special {
        let path = p.to_string_lossy();
        if let Some(name) = crow_win32::files::display_name(&path) {
            all.push(Entry {
                name_lower: name.to_lowercase(),
                name,
                path: p.clone(),
                is_dir: false,
                size: None,
                modified: None,
                ..Default::default()
            });
        }
    }
    if let Some(public) = public_desktop()
        && let Ok(shared) = listing::read(&public, false)
    {
        for e in shared {
            if !all.iter().any(|x| x.name_lower == e.name_lower) {
                all.push(e);
            }
        }
    }
    Ok(all)
}

/// The wallpaper of the monitor `mon` (virtual-screen pixels), placed as Windows places it
/// (fill, fit, stretch, center, tile, span), on the background color.
pub fn wallpaper_image(r: &Renderer, mon: PxRect, dpi: u32) -> Option<Image> {
    let wall = wallpaper::for_monitor(mon)
        .inspect_err(|e| eprintln!("wallpaper unavailable: {e}"))
        .ok()?;
    let px = wallpaper_pixels(r, mon, &wall);
    r.image_from_pixels(&px, dpi as f32).ok()
}

fn wallpaper_pixels(r: &Renderer, mon: PxRect, wall: &Wallpaper) -> Pixels {
    let (w, h) = (mon.width().max(1) as u32, mon.height().max(1) as u32);
    let (br, bg, bb) = wall.background;
    let mut px = None;
    if let Some(path) = &wall.path
        && let Ok((iw, ih)) = r.file_image_size(path)
        && iw > 0
        && ih > 0
    {
        // One picture across all displays.
        let (over, at) = match wall.fit {
            Fit::Span => {
                let all = across(mon);
                (all, (all.left - mon.left, all.top - mon.top))
            }
            _ => (mon, (0, 0)),
        };
        let (mw, mh) = (over.width() as f64, over.height() as f64);
        let (iw, ih) = (iw as f64, ih as f64);
        let (dw, dh) = match wall.fit {
            Fit::Stretch => (mw, mh),
            Fit::Fit => {
                let s = (mw / iw).min(mh / ih);
                (iw * s, ih * s)
            }
            Fit::Center | Fit::Tile => (iw, ih),
            Fit::Fill | Fit::Span => {
                let s = (mw / iw).max(mh / ih);
                (iw * s, ih * s)
            }
        };
        let (dw, dh) = (dw.round() as i32, dh.round() as i32);
        let (dx, dy) = match wall.fit {
            Fit::Tile => (0, 0),
            _ => (
                at.0 + (over.width() - dw) / 2,
                at.1 + (over.height() - dh) / 2,
            ),
        };
        let (x0, y0) = (dx.max(0), dy.max(0));
        let (x1, y1) = ((dx + dw).min(w as i32), (dy + dh).min(h as i32));
        if x1 > x0 && y1 > y0 {
            match r.decode_file_region(
                path,
                (dw as u32, dh as u32),
                (x0 - dx, y0 - dy, x1 - x0, y1 - y0),
            ) {
                Ok(img) if wall.fit == Fit::Tile => px = Some((tiled(&img, w, h), 0, 0)),
                Ok(img) => px = Some((img, x0 as u32, y0 as u32)),
                Err(e) => eprintln!("wallpaper decode failed: {e}"),
            }
        }
    }
    match px {
        // Nothing of the color is seen.
        Some((img, ..)) if (img.width, img.height) == (w, h) => img,
        picture => {
            let mut all = Pixels {
                width: w,
                height: h,
                data: [bb, bg, br, 255].repeat((w * h) as usize),
            };
            if let Some((img, x, y)) = picture {
                paste(&mut all, &img, x, y);
            }
            all
        }
    }
}

/// All displays together, of which `mon` is one.
fn across(mon: PxRect) -> PxRect {
    let all = crow_win32::monitor::all();
    all.iter().map(|(m, _)| m.monitor).fold(mon, |a, b| PxRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

/// `one` again and again, from the top left.
fn tiled(one: &Pixels, w: u32, h: u32) -> Pixels {
    let mut all = Pixels {
        width: w,
        height: h,
        data: Vec::with_capacity((w * h * 4) as usize),
    };
    let line = (one.width * 4) as usize;
    for y in 0..h {
        let from = (y % one.height.max(1)) as usize * line;
        let row = &one.data[from..from + line];
        all.data.extend(row.iter().cycle().take((w * 4) as usize));
    }
    all
}

fn paste(dst: &mut Pixels, src: &Pixels, x: u32, y: u32) {
    for row in 0..src.height.min(dst.height.saturating_sub(y)) {
        let n = (src.width.min(dst.width.saturating_sub(x)) * 4) as usize;
        let s = (row * src.width * 4) as usize;
        let d = (((y + row) * dst.width + x) * 4) as usize;
        dst.data[d..d + n].copy_from_slice(&src.data[s..s + n]);
    }
}

/// Posted when a thread has found out which wallpaper it should be.
const FOUND: u32 = crow_win32::msg::WM_APP + 22;

/// Without Explorer: the wallpaper of one display, on a window below everything. Wallpaper
/// apps draw above it (`crow_win32::desktop_host`).
///
/// It is kept as it was shown last (`crow_render::kept`), so that it is there at once the
/// next time; whether it still is the right one is asked after that.
struct Wall {
    /// Which display, in Windows' order.
    index: usize,
    /// For measuring: out of sight.
    measured: bool,
    /// Which wallpaper it is, as far as is known.
    shown: Option<Wallpaper>,
    /// What a thread finds out about that.
    found: Arc<Mutex<Option<Wallpaper>>>,
    asked: bool,
}

impl Wall {
    /// Its display, if there is one (still).
    fn display(&self) -> Option<PxRect> {
        let all = match self.measured {
            true => crate::measure::displays(),
            false => crow_win32::monitor::all(),
        };
        all.get(self.index).map(|(m, _)| m.monitor)
    }

    /// Covers its display; false when there is no such display (any more).
    fn place(&mut self, win: Win) -> bool {
        let Some(r) = self.display() else {
            return false;
        };
        let aside = if self.measured {
            crate::measure::left()
        } else {
            0
        };
        win.set_rect_px(r.left + aside, r.top, r.right + aside, r.bottom);
        win.invalidate();
        true
    }

    /// Windows keeps what was drawn, and the next time is for another wallpaper or display: so
    /// nothing of it stays here.
    fn draw(&mut self, win: Win) -> crow_win32::Result<()> {
        let Some(mon) = self.display() else {
            return Ok(());
        };
        let wall = match self.shown.take().or_else(|| wallpaper::known(mon)) {
            Some(w) => w,
            None => wallpaper::for_monitor(mon)?,
        };
        let name = format!("wallpaper-{}", self.index);
        let of = kept::stamp(wall.path.as_deref().unwrap_or_default());
        let key = format!("{wall:?} {of} {}x{}", mon.width(), mon.height());
        if !kept::show(win, &name, &key) {
            let px = wallpaper_pixels(&Renderer::new()?, mon, &wall);
            kept::show_pixels(win, &px);
            let keep = move || kept::keep(&name, &key, &px);
            let _ = std::thread::Builder::new().spawn(keep);
        }
        self.shown = Some(wall);
        if !self.asked {
            self.asked = true;
            self.ask(win, mon);
        }
        Ok(())
    }

    /// Finds out, on a thread, whether the wallpaper is another one.
    fn ask(&self, win: Win, mon: PxRect) {
        let found = self.found.clone();
        let _ = std::thread::Builder::new()
            .name("wallpaper".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                if let (Ok(w), Ok(mut f)) = (wallpaper::for_monitor(mon), found.lock()) {
                    *f = Some(w);
                    win.post(FOUND, 0, 0);
                }
            });
    }
}

impl WindowHandler for Wall {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            crow_win32::msg::WM_CREATE => {
                self.place(win);
            }
            WM_ERASEBKGND => return Some(1),
            crate::measure::PAINT | WM_PAINT => match win.paint(|| self.draw(win)) {
                Ok(()) => crow_win32::trace::mark("wallpaper drawn"),
                Err(e) => eprintln!("wallpaper not drawn: {e}"),
            },
            FOUND => {
                let found = self.found.lock().ok().and_then(|mut f| f.take());
                if found.is_some() && found != self.shown {
                    self.shown = found;
                    win.invalidate();
                }
            }
            // Displays come and go (unplugged, asleep), and so does the wallpaper of each.
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                (self.shown, self.asked) = (None, false);
                let there = self.place(win);
                if there != win.hwnd().is_visible() {
                    win.set_visible(there);
                }
            }
            // SPI_SETDESKWALLPAPER (20): the wallpaper changed.
            WM_SETTINGCHANGE if m.wparam == 20 => {
                let now = self.display().and_then(|m| wallpaper::for_monitor(m).ok());
                (self.shown, self.asked) = (now, true);
                self.place(win);
            }
            _ => return None,
        }
        Some(0)
    }
}

/// One wallpaper window per display, at the very bottom. A window whose display is gone stays,
/// hidden, for the next one.
pub struct Walls {
    class: WindowClass,
    windows: Vec<Window>,
    measured: bool,
}

impl Walls {
    pub fn new(measured: bool) -> crow_win32::Result<Self> {
        let name = if measured {
            crate::measure::WALL_CLASS
        } else {
            WALL_CLASS
        };
        let mut w = Self {
            class: WindowClass::register(name)?,
            windows: Vec::new(),
            measured,
        };
        w.fit()?;
        Ok(w)
    }

    /// Makes the windows for displays that have none yet.
    pub fn fit(&mut self) -> crow_win32::Result<()> {
        let displays = match self.measured {
            true => crate::measure::displays().len(),
            false => crow_win32::monitor::all().len(),
        };
        for index in self.windows.len()..displays {
            let w = wall(&self.class, index, self.measured)?;
            self.windows.push(w);
        }
        Ok(())
    }
}

fn wall(class: &WindowClass, index: usize, measured: bool) -> crow_win32::Result<Window> {
    let opts = WindowOptions {
        title: "Wallpaper".into(),
        kind: WindowKind::Desktop,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let wall = Wall {
        index,
        measured,
        shown: None,
        found: Arc::default(),
        asked: false,
    };
    let w = Window::create(class, &opts, Box::new(wall))?;
    // It is painted before it is seen.
    let cloaked = crow_win32::dwm::cloak(w.win().hwnd(), true).is_ok();
    w.show();
    // Below the windows wallpaper apps draw in, which are at the bottom already.
    if let Some(r) = w.win().hwnd().rect() {
        w.win().place(r, false);
    }
    if measured {
        w.win().hwnd().ask(crate::measure::PAINT, 5000);
    } else {
        w.win().paint_now();
    }
    if cloaked {
        let _ = crow_win32::dwm::cloak(w.win().hwnd(), false);
    }
    Ok(w)
}
