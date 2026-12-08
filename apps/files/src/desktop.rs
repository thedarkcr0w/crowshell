//! Files' desktop mode (`crowshell-files --desktop`): the wallpaper and the desktop's icons on
//! a window that covers the main display and stays below every other window
//! (`WindowKind::Desktop`). It is the same app as the file browser: selection, open, rename,
//! delete with undo, cut/copy/paste, drag and drop and the shell menu all work on it.
//!
//! What it shows is the user's Desktop folder and the Public Desktop together, laid out in
//! columns from the top left, as Windows does. Opening a folder opens it in a Files window.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid> (FOLDERID_Desktop,
//!   FOLDERID_PublicDesktop)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-idesktopwallpaper>

use std::path::{Path, PathBuf};

use crow_render::{Image, Pixels, Renderer};
use crow_win32::PxRect;
use crow_win32::wallpaper::{self, Fit};

use crate::listing::{self, Entry};

/// The window class of the desktop (one per session; the dock finds it by this).
pub const CLASS: &str = "CrowShell.Desktop";
/// Grid cell of an icon, DIPs.
pub const CELL_W: f32 = 92.0;
pub const CELL_H: f32 = 98.0;
/// Icon size on the desktop, DIPs.
pub const ICON: f32 = 48.0;

/// The Public Desktop (shared by every user), when it exists.
pub fn public_desktop() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("PUBLIC")?).join("Desktop");
    p.is_dir().then_some(p)
}

/// The user's Desktop and the Public Desktop, merged: folders first, then by name, each name
/// once (the user's own wins).
pub fn read(user: &Path) -> std::io::Result<Vec<Entry>> {
    let mut all = listing::read(user, false)?;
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

/// Where icon `k` goes: columns from the top left of `area` (DIPs), as on Windows' desktop.
pub fn cell(k: usize, area: (f32, f32, f32, f32)) -> (f32, f32) {
    let (x, y, _, h) = area;
    let rows = ((h / CELL_H).floor() as usize).max(1);
    let (col, row) = (k / rows, k % rows);
    (x + col as f32 * CELL_W, y + row as f32 * CELL_H)
}

/// The wallpaper of the monitor `mon` (virtual-screen pixels), placed as Windows places it
/// (fill, fit, stretch, center, span as fill, tile as center), on the background color.
pub fn wallpaper_image(r: &Renderer, mon: PxRect, dpi: u32) -> Option<Image> {
    let wall = wallpaper::for_monitor(mon)
        .inspect_err(|e| eprintln!("wallpaper unavailable: {e}"))
        .ok()?;
    let (w, h) = (mon.width().max(1) as u32, mon.height().max(1) as u32);
    let (br, bg, bb) = wall.background;
    let mut px = Pixels {
        width: w,
        height: h,
        data: [bb, bg, br, 255].repeat((w * h) as usize),
    };
    if let Some(path) = &wall.path
        && let Ok((iw, ih)) = r.file_image_size(path)
        && iw > 0
        && ih > 0
    {
        let (mw, mh, iw, ih) = (w as f64, h as f64, iw as f64, ih as f64);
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
        let (dx, dy) = ((w as i32 - dw) / 2, (h as i32 - dh) / 2);
        let (x0, y0) = (dx.max(0), dy.max(0));
        let (x1, y1) = ((dx + dw).min(w as i32), (dy + dh).min(h as i32));
        if x1 > x0 && y1 > y0 {
            match r.decode_file_region(
                path,
                (dw as u32, dh as u32),
                (x0 - dx, y0 - dy, x1 - x0, y1 - y0),
            ) {
                Ok(img) => paste(&mut px, &img, x0 as u32, y0 as u32),
                Err(e) => eprintln!("wallpaper decode failed: {e}"),
            }
        }
    }
    r.image_from_pixels(&px, dpi as f32).ok()
}

fn paste(dst: &mut Pixels, src: &Pixels, x: u32, y: u32) {
    for row in 0..src.height.min(dst.height.saturating_sub(y)) {
        let n = (src.width.min(dst.width.saturating_sub(x)) * 4) as usize;
        let s = (row * src.width * 4) as usize;
        let d = (((y + row) * dst.width + x) * 4) as usize;
        dst.data[d..d + n].copy_from_slice(&src.data[s..s + n]);
    }
}

#[cfg(test)]
mod tests {
    use super::{CELL_H, CELL_W, cell};

    #[test]
    fn icons_fill_columns_first() {
        let area = (10.0, 20.0, 1000.0, 3.0 * CELL_H + 5.0); // three rows fit
        assert_eq!(cell(0, area), (10.0, 20.0));
        assert_eq!(cell(2, area), (10.0, 20.0 + 2.0 * CELL_H));
        assert_eq!(cell(3, area), (10.0 + CELL_W, 20.0));
    }
}
