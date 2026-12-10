//! Where a program's window was when it was closed: there it is again the next time, as large
//! as it was. One small file for each kind of window, in `%LOCALAPPDATA%\CrowShell\windows`.
//!
//! Where that display is gone, Windows says where the window goes, as at the first time. A
//! second window of a program does not lie exactly on the first.

use std::path::PathBuf;

use crow_win32::{Hwnd, PxRect, Win, Window, monitor};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Kept {
    /// With its frame, where it is when it is not maximized.
    at: PxRect,
    maximized: bool,
    /// Of the display it was on.
    dpi: u32,
}

impl Kept {
    fn text(&self) -> String {
        let (r, m) = (self.at, u8::from(self.maximized));
        format!(
            "{} {} {} {} {m} {}\n",
            r.left, r.top, r.right, r.bottom, self.dpi
        )
    }

    fn parse(s: &str) -> Option<Self> {
        let mut n = s.split_whitespace().map(|n| n.parse::<i32>().ok());
        let mut n = || n.next().flatten();
        let at = PxRect {
            left: n()?,
            top: n()?,
            right: n()?,
            bottom: n()?,
        };
        let (m, dpi) = (n()?, n()?);
        let sane = |v: i32| v.unsigned_abs() < 1 << 20;
        let all = [at.left, at.top, at.right, at.bottom].into_iter().all(sane);
        let some = all && at.width() > 0 && at.height() > 0 && (48..=960).contains(&dpi);
        some.then_some(Self {
            at,
            maximized: m == 1,
            dpi: dpi as u32,
        })
    }

    /// Where it goes: on one of the displays (what there is room on, and their DPI), unless
    /// it was on none of these. `other` is a window that is there already.
    fn place(&self, displays: &[(PxRect, u32)], other: Option<PxRect>) -> Option<PxRect> {
        let r = self.at;
        let cx = r.left + r.width() / 2;
        let has =
            |d: &PxRect, x, y| (d.left..d.right).contains(&x) && (d.top..d.bottom).contains(&y);
        let on = |y| displays.iter().find(|(d, _)| has(d, cx, y));
        // The middle, or its title.
        let (work, dpi) = *on(r.top + r.height() / 2).or_else(|| on(r.top + 16))?;
        let scaled = |v: i32| (i64::from(v) * i64::from(dpi) / i64::from(self.dpi)) as i32;
        // A window's frame is wider than it looks: it may be a little outside.
        let edge = dpi as i32 / 10;
        let w = scaled(r.width()).min(work.width() + 2 * edge);
        let h = scaled(r.height()).min(work.height() + edge);
        let into = |v: i32, from: i32, to: i32| v.min(to).max(from);
        let mut left = into(r.left, work.left - edge, work.right + edge - w);
        let mut top = into(r.top, work.top, work.bottom + edge - h);
        if other.is_some_and(|o| (o.left - left).abs() < edge && (o.top - top).abs() < edge) {
            (left, top) = (left + 3 * edge, top + 3 * edge);
            if left + w > work.right + edge || top + h > work.bottom + edge {
                (left, top) = (work.left, work.top);
            }
        }
        Some(PxRect {
            left,
            top,
            right: left + w,
            bottom: top + h,
        })
    }
}

fn file(class: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA")?;
    let name = class.strip_prefix("CrowShell.").unwrap_or(class);
    let dir = PathBuf::from(dir).join("CrowShell").join("windows");
    Some(dir.join(name.to_lowercase()))
}

/// Not in checks: their windows are somewhere else.
fn checking() -> bool {
    std::env::var_os("CROWSHELL_TEST_MONITOR").is_some()
}

/// Puts a window that was just made, and is not shown yet, where the last one of its class
/// was; whether that was maximized. `None` when nothing is known of it.
pub fn restore(window: &Window, class: &str) -> Option<bool> {
    if checking() {
        return None;
    }
    let kept = Kept::parse(&std::fs::read_to_string(file(class)?).ok()?)?;
    let displays: Vec<(PxRect, u32)> = monitor::all()
        .into_iter()
        .map(|(m, _)| m.work)
        .map(|w| {
            let (x, y) = (w.left + w.width() / 2, w.top + w.height() / 2);
            (w, monitor::dpi_at(x, y))
        })
        .collect();
    let mine = window.win();
    let other = Hwnd::find_by_class(class)
        .filter(|h| *h != mine.hwnd() && h.is_visible())
        .and_then(Hwnd::rect);
    let r = kept.place(&displays, other)?;
    // The second time for a display with another DPI: on arriving there it was scaled.
    for _ in 0..2 {
        mine.set_rect_px(r.left, r.top, r.right, r.bottom);
    }
    Some(kept.maximized)
}

/// [`restore`], then shows it.
pub fn show(window: &Window, class: &str) {
    match restore(window, class) {
        Some(true) => window.show_maximized(),
        _ => window.show(),
    }
}

/// Keeps where a window is that is about to go: at `WM_CLOSE`, for at `WM_DESTROY` it is hidden
/// already.
pub fn keep(win: Win, class: &str) {
    let h = win.hwnd();
    // One that fills the screen for a while is not how it usually is.
    if checking() || !h.is_visible() || !h.has_caption() {
        return;
    }
    let (Some((at, restores)), Some(to)) = (h.restored_rect(), file(class)) else {
        return;
    };
    let kept = Kept {
        at,
        maximized: h.is_maximized() || h.is_minimized() && restores,
        dpi: win.dpi(),
    };
    let text = kept.text();
    if std::fs::read_to_string(&to).is_ok_and(|s| s == text) {
        return;
    }
    let kept = to
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| crow_win32::saving::whole_with(&to, text.as_bytes()));
    if let Err(e) = kept {
        eprintln!("the window's place is not kept: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, w: i32, h: i32) -> PxRect {
        PxRect {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }

    fn kept(at: PxRect) -> Kept {
        Kept {
            at,
            maximized: false,
            dpi: 96,
        }
    }

    #[test]
    fn it_is_where_it_was() {
        let k = kept(r(300, 200, 800, 600));
        assert_eq!(Kept::parse(&k.text()), Some(k));
        assert_eq!(Kept::parse("1 2 3"), None);
        assert_eq!(Kept::parse("9 9 9 9 0 96"), None);
        assert_eq!(Kept::parse("-2147483648 0 9 9 0 96"), None);
        let one = (r(0, 0, 1920, 1040), 96);
        let two = (r(1920, 0, 2560, 1400), 144);
        assert_eq!(k.place(&[one, two], None), Some(k.at));
        // Not on the one that is there; in the corner where there is no more room.
        let other = Some(r(302, 198, 900, 500));
        assert_eq!(k.place(&[one], other), Some(r(327, 227, 800, 600)));
        let k = kept(r(1120, 440, 800, 600));
        assert_eq!(k.place(&[one], Some(k.at)), Some(r(0, 0, 800, 600)));
        // The display is gone; or it has another scale now.
        let k = kept(r(2500, 300, 800, 600));
        assert_eq!(k.place(&[one], None), None);
        assert_eq!(k.place(&[one, two], None), Some(r(2500, 300, 1200, 900)));
        // It is smaller than it was.
        let k = kept(r(-500, 20, 2400, 1200));
        assert_eq!(k.place(&[one], None), Some(r(-9, 0, 1938, 1049)));
    }

    #[test]
    fn partly_outside_it_comes_back_in() {
        let one = (r(0, 0, 1920, 1040), 96);
        let k = kept(r(-300, 900, 800, 600));
        assert_eq!(k.place(&[one], None), Some(r(-9, 449, 800, 600)));
    }
}
