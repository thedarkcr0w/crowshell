//! What the taskbar's menus had for windows in Windows XP, 7 and 10, and Windows 11 left
//! out: "Cascade windows", "Show windows stacked", "Show windows side by side" (and their
//! Undo) and "Show the desktop" on the dock's own menu; and with Shift and the right button on
//! an app, its window's own menu (Restore, Move, Size, Minimize, Maximize, Close), or for an
//! app with several windows, the same for all of them.
//!
//! Windows are arranged on the display each is on, the one in front first; minimized ones
//! stay as they are, unless they are an app's that was asked for. Nothing waits for the
//! windows: they are moved with posted requests (`Hwnd::move_to`), not Windows'
//! `CascadeWindows` and `TileWindows`, which wait for each. The geometry is pure.

use crow_ui::menu::Entry;
use crow_win32::{Hwnd, PxRect, Win, dpi, dwm, monitor};

use crate::{App, snap};

// Menu items.
const CASCADE: usize = 8400;
const STACKED: usize = 8401;
const SIDE_BY_SIDE: usize = 8402;
const UNDO: usize = 8403;
const DESKTOP: usize = 8404;
const RESTORE: usize = 8410;
const MOVE: usize = 8411;
const SIZE: usize = 8412;
const MINIMIZE: usize = 8413;
const MAXIMIZE: usize = 8414;
const CLOSE: usize = 8415;
const RESTORE_ALL: usize = 8416;
const MINIMIZE_ALL: usize = 8417;
const CLOSE_ALL: usize = 8418;
const END: usize = 8420;

/// How far each window of a cascade is from the one behind it, in DIPs: its title shows.
const STEP: f32 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cascade,
    Stacked,
    SideBySide,
}

impl Kind {
    fn undo_label(self) -> &'static str {
        match self {
            Kind::Cascade => "Undo Cascade",
            Kind::Stacked => "Undo Show stacked",
            Kind::SideBySide => "Undo Show side by side",
        }
    }
}

/// How a window was before it was arranged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Was {
    Normal,
    Maximized,
    Minimized,
}

/// A window, where it was when neither minimized nor maximized, and how it was.
type Before = (Hwnd, PxRect, Was);

#[derive(Default)]
pub struct Cascade {
    /// What was arranged last, and where each window was before (its restored place).
    undo: Option<(Kind, Vec<Before>)>,
    /// The windows the open window menu is about; `None` for the dock's menu (all of them).
    menu: Option<Vec<Hwnd>>,
}

/// `n` windows beside each other in `work`: in columns (`side_by_side`) or rows, up to three;
/// more go into a grid as nearly square as can be, the later lines with one more. The first
/// window is at the top left.
pub fn tiles(work: PxRect, n: usize, side_by_side: bool) -> Vec<PxRect> {
    if n == 0 {
        return Vec::new();
    }
    let lines = if n <= 3 {
        n
    } else {
        (n as f64).sqrt().ceil() as usize
    };
    let (across, along) = match side_by_side {
        true => (work.width(), work.height()),
        false => (work.height(), work.width()),
    };
    let cut = |len: i32, i: usize, of: usize| (len as i64 * i as i64 / of as i64) as i32;
    let mut all = Vec::with_capacity(n);
    for line in 0..lines {
        // The extra windows go to the last lines.
        let count = n / lines + usize::from(line >= lines - n % lines);
        let (a0, a1) = (cut(across, line, lines), cut(across, line + 1, lines));
        for k in 0..count {
            let (b0, b1) = (cut(along, k, count), cut(along, k + 1, count));
            all.push(match side_by_side {
                true => PxRect {
                    left: work.left + a0,
                    top: work.top + b0,
                    right: work.left + a1,
                    bottom: work.top + b1,
                },
                false => PxRect {
                    left: work.left + b0,
                    top: work.top + a0,
                    right: work.left + b1,
                    bottom: work.top + a1,
                },
            });
        }
    }
    all
}

/// `n` windows one in front of the other in `work`, each `step` pixels further right and down,
/// two thirds of it large; the first window is the one in front (the last place). Back to the
/// top left where there is no more room.
pub fn cascade(work: PxRect, n: usize, step: i32) -> Vec<PxRect> {
    let step = step.max(1);
    let (w, h) = (work.width() * 2 / 3, work.height() * 2 / 3);
    let room = ((work.width() - w).min(work.height() - h) / step).max(0) as usize + 1;
    (0..n)
        .map(|k| {
            let at = (n - 1 - k) % room;
            let off = step * at as i32;
            PxRect {
                left: work.left + off,
                top: work.top + off,
                right: work.left + off + w,
                bottom: work.top + off + h,
            }
        })
        .collect()
}

/// The windows by display (its work area), each list in the order given.
fn by_display(windows: &[Hwnd]) -> Vec<(PxRect, Vec<Hwnd>)> {
    let mut out: Vec<(PxRect, Vec<Hwnd>)> = Vec::new();
    for &h in windows {
        // A minimized window is far away: where it comes back counts.
        let place = match h.is_minimized() {
            true => h.restored_rect().map(|(r, _)| r),
            false => h.rect(),
        };
        let mon =
            place.and_then(|r| monitor::containing((r.left + r.right) / 2, (r.top + r.bottom) / 2));
        let Some(work) = mon.or_else(|| monitor::of_window(h)).map(|m| m.work) else {
            continue;
        };
        match out.iter_mut().find(|(w, _)| *w == work) {
            Some((_, v)) => v.push(h),
            None => out.push((work, vec![h])),
        }
    }
    out
}

/// Where a window is when it is neither minimized nor maximized, and how it is.
fn before(h: Hwnd) -> Option<Before> {
    let was = match (h.is_minimized(), h.is_maximized()) {
        (true, _) => Was::Minimized,
        (_, true) => Was::Maximized,
        _ => Was::Normal,
    };
    let rect = match was {
        Was::Normal => h.rect()?,
        _ => h.restored_rect()?.0,
    };
    Some((h, rect, was))
}

/// Moves a window so that what is seen of it is at `at`; one that can't be resized only goes
/// there, as large as it is.
fn put(h: Hwnd, at: PxRect) {
    if h.is_minimized() {
        // Its borders aren't known.
        h.restore();
        h.move_to(at);
        return;
    }
    let Some(window) = h.rect() else { return };
    let mut frame = dwm::frame_bounds(h).unwrap_or(window);
    if h.is_maximized() {
        frame = snap::unmaximized(window, frame);
        h.restore();
    }
    let at = match h.can_resize() {
        true => at,
        false => PxRect {
            right: at.left + frame.width(),
            bottom: at.top + frame.height(),
            ..at
        },
    };
    h.move_to(snap::outer(at, window, frame));
}

impl App {
    /// The entries of the dock's menu for its windows.
    pub(crate) fn arrange_entries(&self) -> Vec<Entry> {
        let undo = self.cascade.undo.as_ref();
        let undo = undo.filter(|(_, v)| v.iter().any(|(h, _, _)| h.is_window()));
        entries(undo.map(|(k, _)| *k), self.desktop_shown.is_some())
    }

    /// The windows a menu of the dock's arranges: those it lists that are seen, the one in
    /// front first.
    fn to_arrange(&self) -> Vec<Hwnd> {
        let mut v = self.open_windows();
        v.retain(|h| h.is_visible() && !h.is_hung());
        v
    }

    /// Arranges `windows` (the one in front first), each on its display.
    fn arrange(&mut self, kind: Kind, windows: Vec<Hwnd>) {
        let windows: Vec<Hwnd> = windows.into_iter().filter(|h| !h.is_hung()).collect();
        if windows.is_empty() {
            return;
        }
        self.cascade.undo = Some((kind, windows.iter().filter_map(|h| before(*h)).collect()));
        for (work, group) in by_display(&windows) {
            let places = match kind {
                Kind::Cascade => {
                    let d = monitor::dpi_at(work.left + 1, work.top + 1);
                    cascade(work, group.len(), dpi::to_px(STEP, d))
                }
                Kind::Stacked => tiles(work, group.len(), false),
                Kind::SideBySide => tiles(work, group.len(), true),
            };
            for (h, at) in group.into_iter().zip(places) {
                self.snap_restore.remove(&h);
                put(h, at);
            }
        }
    }

    /// Puts the windows back where they were before they were arranged.
    fn undo_arrange(&mut self) {
        let Some((_, all)) = self.cascade.undo.take() else {
            return;
        };
        for (h, rect, was) in all.into_iter().rev() {
            if !h.is_window() {
                continue;
            }
            if h.is_minimized() || h.is_maximized() {
                h.restore();
            }
            h.move_to(rect);
            match was {
                Was::Maximized => h.maximize(),
                Was::Minimized => {
                    h.minimize();
                }
                Was::Normal => {}
            }
        }
    }

    /// Shift and the right button on app `i`: its window's menu, or that of all its windows.
    /// Whether there was one (an app that isn't running has none).
    pub(crate) fn window_menu_of_app(&mut self, win: Win, i: usize) -> bool {
        let Some(app) = self.dock.apps.items.get(i) else {
            return false;
        };
        // In the order they are seen in, the one in front first.
        let mut windows: Vec<Hwnd> = crow_win32::toplevel::enumerate();
        windows.retain(|h| app.windows.contains(h));
        if windows.is_empty() {
            return false;
        }
        let entries = match windows.as_slice() {
            [one] => one_window(*one),
            all => group(&String::from_utf16_lossy(&app.name), all.len()),
        };
        self.cascade.menu = Some(windows);
        self.hide_preview(win);
        let Some(anchor) = self.layout(win).apps.get(i).copied() else {
            return false;
        };
        self.open_menu(win, anchor, entries);
        true
    }

    /// Whether a picked item was one of these, and then does it.
    pub(crate) fn arrange_pick(&mut self, id: usize) -> bool {
        if !(CASCADE..END).contains(&id) {
            return false;
        }
        let of_app = self.cascade.menu.take();
        let menu: Vec<Hwnd> = (of_app.iter().flatten())
            .filter(|h| h.is_window())
            .copied()
            .collect();
        let kind = match id {
            CASCADE => Some(Kind::Cascade),
            STACKED => Some(Kind::Stacked),
            SIDE_BY_SIDE => Some(Kind::SideBySide),
            _ => None,
        };
        if let Some(kind) = kind {
            // Of an app's windows, or of all.
            let windows = match of_app {
                None => self.to_arrange(),
                Some(_) => menu,
            };
            self.arrange(kind, windows);
            return true;
        }
        match id {
            UNDO => self.undo_arrange(),
            DESKTOP => self.show_desktop(),
            RESTORE_ALL => {
                for h in menu.iter().rev() {
                    if h.is_minimized() {
                        h.restore_behind();
                    }
                }
                if let Some(first) = menu.first() {
                    first.activate();
                }
            }
            MINIMIZE_ALL => {
                for h in &menu {
                    h.minimize();
                }
            }
            CLOSE_ALL => menu.iter().for_each(|h| h.request_close()),
            _ => {
                let Some(&h) = menu.first() else { return true };
                match id {
                    RESTORE => h.restore(),
                    MINIMIZE => {
                        h.minimize();
                    }
                    MAXIMIZE => h.maximize(),
                    MOVE | SIZE => {
                        // Moved by the keyboard: it has to have it.
                        crate::multitask::bring(h);
                        h.start_moving(id == SIZE);
                    }
                    CLOSE => h.request_close(),
                    _ => {}
                }
            }
        }
        true
    }

    /// The dock's menu is opening: what an app's window menu was about is no more.
    pub(crate) fn forget_window_menu(&mut self) {
        self.cascade.menu = None;
    }
}

fn item(id: usize, glyph: char, label: &str, enabled: bool) -> Entry {
    Entry::Rich {
        id,
        glyph,
        picture: None,
        label: label.into(),
        checked: false,
        enabled,
    }
}

/// The dock's menu's part for windows: what was arranged last can be undone.
pub fn entries(undo: Option<Kind>, desktop_shown: bool) -> Vec<Entry> {
    let mut v = vec![
        item(CASCADE, '\u{E7C4}', "Cascade windows", true),
        item(STACKED, '\u{E90E}', "Show windows stacked", true),
        item(SIDE_BY_SIDE, '\u{E90D}', "Show windows side by side", true),
    ];
    if let Some(k) = undo {
        v.push(item(UNDO, '\u{E7A7}', k.undo_label(), true));
    }
    v.push(item(
        DESKTOP,
        '\u{E8FC}',
        match desktop_shown {
            true => "Show open windows",
            false => "Show the desktop",
        },
        true,
    ));
    v
}

/// The menu of one window, as its title bar's.
fn one_window(h: Hwnd) -> Vec<Entry> {
    let (min, max) = (h.is_minimized(), h.is_maximized());
    let mut title = h.title();
    if title.chars().count() > 40 {
        title = title.chars().take(38).chain("…".chars()).collect();
    }
    vec![
        Entry::Header(title),
        item(RESTORE, '\u{E923}', "Restore", min || max),
        item(MOVE, '\u{E7C2}', "Move", !min && !max),
        item(SIZE, '\u{E740}', "Size", !min && !max && h.can_resize()),
        item(MINIMIZE, '\u{E921}', "Minimize", !min && h.can_minimize()),
        item(MAXIMIZE, '\u{E922}', "Maximize", !max && h.can_maximize()),
        Entry::Separator,
        Entry::Item {
            id: CLOSE,
            glyph: '\u{E8BB}',
            label: "Close".into(),
            danger: true,
        },
    ]
}

/// The menu of an app's `n` windows together.
fn group(name: &str, n: usize) -> Vec<Entry> {
    vec![
        Entry::Header(name.into()),
        item(CASCADE, '\u{E7C4}', "Cascade", true),
        item(STACKED, '\u{E90E}', "Show windows stacked", true),
        item(SIDE_BY_SIDE, '\u{E90D}', "Show windows side by side", true),
        Entry::Separator,
        item(RESTORE_ALL, '\u{E923}', "Restore all windows", true),
        item(MINIMIZE_ALL, '\u{E921}', "Minimize all windows", true),
        Entry::Separator,
        Entry::Item {
            id: CLOSE_ALL,
            glyph: '\u{E8BB}',
            label: format!("Close all {n} windows"),
            danger: true,
        },
    ]
}

/// The menu of an app's windows, for a picture (`CROWSHELL_SNAPSHOT_MENU=windows`).
pub fn group_for_picture() -> Vec<Entry> {
    group("Notepad", 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: PxRect = PxRect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1032,
    };

    fn covers(all: &[PxRect], work: PxRect) {
        let area: i64 = all
            .iter()
            .map(|r| r.width() as i64 * r.height() as i64)
            .sum();
        assert_eq!(area, work.width() as i64 * work.height() as i64, "{all:?}");
        for (i, a) in all.iter().enumerate() {
            assert!(a.left >= work.left && a.right <= work.right, "{a:?}");
            assert!(a.top >= work.top && a.bottom <= work.bottom, "{a:?}");
            for b in &all[i + 1..] {
                let apart = a.right <= b.left
                    || b.right <= a.left
                    || a.bottom <= b.top
                    || b.bottom <= a.top;
                assert!(apart, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn side_by_side_and_stacked_fill_the_display() {
        for n in 1..=12 {
            for side in [true, false] {
                let all = tiles(WORK, n, side);
                assert_eq!(all.len(), n);
                covers(&all, WORK);
            }
        }
        // Two are halves, three are thirds, four are quarters.
        let two = tiles(WORK, 2, true);
        assert_eq!((two[0].right, two[1].left, two[1].bottom), (960, 960, 1032));
        let three = tiles(WORK, 3, false);
        assert_eq!(
            (three[0].bottom, three[2].top, three[2].right),
            (344, 688, 1920)
        );
        let four = tiles(WORK, 4, true);
        assert_eq!(
            four[3],
            PxRect {
                left: 960,
                top: 516,
                right: 1920,
                bottom: 1032
            }
        );
        // Five: a column of one and two of two.
        let five = tiles(WORK, 5, true);
        assert_eq!(five[0].height(), 1032);
        assert_eq!(five[4].height(), 516);
        // Away from the origin, on another display.
        let other = PxRect {
            left: -1280,
            top: 40,
            right: 0,
            bottom: 1024,
        };
        covers(&tiles(other, 7, false), other);
        assert!(tiles(WORK, 0, true).is_empty());
    }

    #[test]
    fn a_cascade_shows_every_title() {
        let all = cascade(WORK, 4, 30);
        // The one in front is last, the furthest down.
        assert_eq!(all[0].top, 90);
        assert_eq!(
            all[3],
            PxRect {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 688
            }
        );
        assert!(all.iter().all(|r| r.width() == 1280 && r.height() == 688));
        // Many: back to the top where there is no more room, never out of the display.
        let many = cascade(WORK, 40, 30);
        assert!(
            many.iter()
                .all(|r| r.bottom <= WORK.bottom && r.right <= WORK.right)
        );
        assert_eq!(cascade(WORK, 0, 30), Vec::new());
        // A display too small for a step.
        let tiny = PxRect {
            left: 0,
            top: 0,
            right: 10,
            bottom: 10,
        };
        assert!(
            cascade(tiny, 3, 30)
                .iter()
                .all(|r| r.left == 0 && r.top == 0)
        );
    }

    #[test]
    fn undo_is_offered_for_what_was_done() {
        let label = |e: &Entry| match e {
            Entry::Rich { label, .. } => label.clone(),
            _ => String::new(),
        };
        let v = entries(Some(Kind::SideBySide), false);
        let labels: Vec<String> = v.iter().map(label).collect();
        assert!(
            labels.contains(&"Undo Show side by side".into()),
            "{labels:?}"
        );
        assert_eq!(labels.last().unwrap(), "Show the desktop");
        let v = entries(None, true);
        assert_eq!(v.len(), 4);
        assert_eq!(label(&v[3]), "Show open windows");
    }
}
