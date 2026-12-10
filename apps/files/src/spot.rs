//! Where things are put: the window where the last one was closed, and what is made on the
//! desktop or dropped there at that place.
//!
//! The window's place is in `%LOCALAPPDATA%\CrowShell\files-window`, as "left top right bottom
//! maximized preview" (pixels).

use std::path::PathBuf;

use crow_win32::{Hwnd, PxRect, Win, dpi, monitor};

use crate::{App, CLASS};

/// So far from the window that is there already (DIPs).
const ASIDE: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub rect: PxRect,
    pub maximized: bool,
    /// The preview pane is open.
    pub preview: bool,
}

impl Spot {
    fn file() -> Option<PathBuf> {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
        Some(dir.join("files-window"))
    }

    pub fn load() -> Option<Self> {
        Self::parse(&std::fs::read_to_string(Self::file()?).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let n: Vec<i32> = text
            .split_whitespace()
            .map_while(|w| w.parse().ok())
            .collect();
        let [left, top, right, bottom, maximized, preview] = n[..] else {
            return None;
        };
        let wide = right.checked_sub(left)? >= 200 && bottom.checked_sub(top)? >= 150;
        wide.then_some(Self {
            rect: PxRect {
                left,
                top,
                right,
                bottom,
            },
            maximized: maximized != 0,
            preview: preview != 0,
        })
    }

    fn text(&self) -> String {
        let r = self.rect;
        let n = |b: bool| i32::from(b);
        format!(
            "{} {} {} {} {} {}\n",
            r.left,
            r.top,
            r.right,
            r.bottom,
            n(self.maximized),
            n(self.preview)
        )
    }

    /// Keeps where a window is that is being closed.
    pub fn keep(win: Win, preview: bool) {
        let h = win.hwnd();
        let Some((rect, was_maximized)) = h.restored_rect() else {
            return;
        };
        let spot = Self {
            rect,
            maximized: h.is_maximized() || h.is_minimized() && was_maximized,
            preview,
        };
        if Self::load() == Some(spot) {
            return;
        }
        let kept = Self::file().map(|f| {
            let tmp = f.with_extension("tmp");
            std::fs::write(&tmp, spot.text()).and_then(|_| std::fs::rename(tmp, f))
        });
        if let Some(Err(e)) = kept {
            eprintln!("where the window was isn't kept: {e}");
        }
    }

    /// On the displays there are: beside a window of Files that is there, else where it was.
    /// `None` when that is nowhere.
    pub fn now(mut self) -> Option<Self> {
        let works: Vec<PxRect> = monitor::all().iter().map(|(m, _)| m.work).collect();
        let other = Hwnd::find_by_class(CLASS).filter(|h| !h.is_minimized());
        if let Some(r) = other.and_then(|h| Some(h.restored_rect()?.0)) {
            let by = dpi::to_px(ASIDE, dpi::system_dpi());
            let (w, h) = (self.rect.width(), self.rect.height());
            let (left, top) = (r.left + by, r.top + by);
            self.rect = PxRect {
                left,
                top,
                right: left + w,
                bottom: top + h,
            };
        }
        self.rect = within(self.rect, &works)?;
        Some(self)
    }
}

/// `r` on the display that the middle of its top is on, and not larger than that. (Pure; unit
/// tested.)
fn within(r: PxRect, works: &[PxRect]) -> Option<PxRect> {
    let (x, y) = ((r.left + r.right) / 2, r.top + 20);
    let w = works
        .iter()
        .find(|w| (w.left..w.right).contains(&x) && (w.top..w.bottom).contains(&y))?;
    let (width, height) = (r.width().min(w.width()), r.height().min(w.height()));
    // A window may hang over the sides, but not below: it would be lost there.
    let top = r.top.min(w.bottom - height).max(w.top);
    let left = r.left;
    Some(PxRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    })
}

impl App {
    /// The one that is selected, which was just made.
    pub(crate) fn land_selected(&mut self) {
        let made = self.model.selected_entry().map(|e| e.path.clone());
        self.land(&made.into_iter().collect::<Vec<_>>());
    }

    /// Desktop mode: what was just made goes where it was made (a place in the window, DIPs).
    pub(crate) fn land(&mut self, made: &[PathBuf]) {
        let Some((x, y)) = self.landing.take().filter(|_| self.model.desktop) else {
            return;
        };
        let m = &mut self.model;
        let at = |p: &PathBuf| (0..m.view.len()).find(|&k| m.path_at(k) == Some(p));
        let mut moved: Vec<usize> = made.iter().filter_map(at).collect();
        moved.sort_unstable();
        let Some(first) = moved.first().and_then(|k| m.desk.cells.get(*k)) else {
            return;
        };
        let by = (x - first.x - first.w / 2.0, y - first.y - first.h / 2.0);
        m.change_desk(|desk, items| desk.move_by(&moved, by, items));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> PxRect {
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn places_there_and_back() {
        let s = Spot {
            rect: r(-1900, 40, -700, 900),
            maximized: true,
            preview: false,
        };
        assert_eq!(Spot::parse(&s.text()), Some(s));
        for odd in ["", "1 2 3", "a b c d e f", "0 0 10 10 0 0", "9 9 -9 -9 0 0"] {
            assert_eq!(Spot::parse(odd), None, "{odd}");
        }
    }

    #[test]
    fn windows_are_seen() {
        let works = [r(0, 0, 1920, 1040), r(1920, 0, 3840, 1080)];
        let on = |x| within(x, &works);
        assert_eq!(on(r(100, 100, 1300, 800)), Some(r(100, 100, 1300, 800)));
        // On a display that is gone.
        assert_eq!(on(r(-1800, 100, -600, 800)), None);
        // Below the screen's edge, or larger than it.
        assert_eq!(on(r(100, 900, 1300, 1600)), Some(r(100, 340, 1300, 1040)));
        assert_eq!(on(r(0, 0, 2500, 2000)), Some(r(0, 0, 1920, 1040)));
    }
}
