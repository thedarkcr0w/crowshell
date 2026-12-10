//! Windows beside each other, where Explorer is not there to do it: Win+Z and the layouts,
//! the windows offered for what is left of the display, quarters, neighbours that give way
//! to one that is resized, windows that come to the front together, and windows that go back
//! to a display that is there again. The geometry is in [`crate::snap`] and
//! [`crate::arrange`]; Win+arrows and dragging begin in `main`. All options but the first
//! are off unless the user wants them.

use std::collections::HashSet;

use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::winkey::Action;
use crow_win32::{Hwnd, Msg, PxRect, Win, Window, WindowClass, dwm, monitor, otherwin};

use crate::arrange::{self, Arrow, Groups, Layout};
use crate::drag_snap::{Ways, Zone};
use crate::places::{Places, Spot};
use crate::{App, create_panel, snap, snap_assist, snap_layouts};

/// One-shot: the displays have settled.
pub const TIMER_PLACES: usize = 82;
const PLACES_MS: u32 = 2500;

const KEY_LAYOUTS: i32 = 150;
/// No window gets smaller than this because its neighbour got larger.
const LEAST: (i32, i32) = (240, 160);

type Panel<M> = Option<(Window, WindowClass, M)>;

#[derive(Default)]
pub struct Snapping {
    key: Option<HotKey>,
    flyout: Panel<snap_layouts::Mailbox>,
    /// What the flyout shows, and the window it is for.
    layouts: Vec<Layout>,
    target: Option<Hwnd>,
    assist: Panel<snap_assist::Mailbox>,
    /// The window that was put somewhere, and what of the display is free.
    put: Option<Hwnd>,
    free: Vec<PxRect>,
    work: PxRect,
    groups: Groups<Hwnd>,
    places: Places<Hwnd>,
}

fn frame_of(h: Hwnd) -> Option<PxRect> {
    dwm::frame_bounds(h).or_else(|| h.rect())
}

/// The window is where it was put.
fn there(h: Hwnd, at: PxRect) -> bool {
    !h.is_minimized() && h.is_visible() && frame_of(h).is_some_and(|f| arrange::close(f, at))
}

fn display_names() -> (HashSet<String>, Vec<monitor::Named>) {
    let all = monitor::named();
    (all.iter().map(|m| m.name.clone()).collect(), all)
}

impl App {
    /// Takes Win+Z, or gives it back.
    pub(crate) fn apply_snapping(&mut self, win: Win) {
        let on = self.settings.snap_layouts && !self.explorer && self.measure.is_none();
        if !on {
            self.snapping.key = None;
        } else if self.snapping.key.is_none() {
            let mods = Mods {
                win: true,
                ..Default::default()
            };
            match HotKey::register(win, KEY_LAYOUTS, mods, b'Z'.into()) {
                Ok(k) => self.snapping.key = Some(k),
                Err(e) => eprintln!("Win+Z unavailable: {e}"),
            }
        }
        self.note_places();
    }

    pub(crate) fn drop_snapping(&mut self) {
        self.snapping = Snapping::default();
    }

    /// What dragging a window may do with it.
    pub(crate) fn drag_ways(&self) -> Ways {
        let s = &self.settings;
        Ways {
            edges: s.snap && s.snap_drag,
            bar: s.snap_bar,
            zones: s.snap_zones,
        }
    }

    /// A window of an app's, not one that can't be moved.
    fn can_move(&self, h: Hwnd) -> bool {
        self.dock.list.entries.iter().any(|e| e.hwnd == h) && !h.is_hung()
    }

    /// Win+Z.
    pub(crate) fn snapping_key(&mut self, win: Win, id: usize) -> bool {
        if id != KEY_LAYOUTS as usize {
            return false;
        }
        let Some(h) = self
            .dock
            .list
            .foreground
            .filter(|h| self.can_move(*h) && h.can_resize() && !h.is_minimized())
            .filter(|h| !self.fullscreen.iter().any(|(f, _)| f == h))
        else {
            return true;
        };
        if self.snapping.flyout.is_none() {
            let made = create_panel(
                "CrowShell.SnapLayouts",
                "CrowShell layouts",
                snap_layouts::Flyout::new,
            );
            match made {
                Ok(f) => self.snapping.flyout = Some(f),
                Err(e) => {
                    eprintln!("layouts unavailable: {e}");
                    return true;
                }
            }
        }
        let (Some(mon), Some((w, _, mailbox))) = (monitor::of_window(h), &self.snapping.flyout)
        else {
            return true;
        };
        let zones = crow_config::zones::Zones::load();
        let own = monitor::named()
            .into_iter()
            .find(|m| m.rects.monitor == mon.monitor)
            .map(|m| zones.of(&m.name).to_vec())
            .unwrap_or_default();
        let layouts = arrange::layouts(snap_layouts::dips(mon.work, Win::dpi_of(h)), &own);
        self.snapping.layouts = layouts.clone();
        self.snapping.target = Some(h);
        *mailbox.borrow_mut() = Some(snap_layouts::Request {
            layouts,
            work: mon.work,
            reply_to: win,
        });
        w.win().post(snap_layouts::SHOW, 0, 0);
        true
    }

    /// A message of the flyout's or of the offered windows'; returns whether it was.
    pub(crate) fn snapping_message(&mut self, win: Win, m: &Msg) -> bool {
        match m.id {
            snap_layouts::PICKED => {
                let (i, j) = (m.wparam >> 8, m.wparam & 0xFF);
                let Some(h) = self.snapping.target.take().filter(|h| h.is_window()) else {
                    return true;
                };
                let layout = self.snapping.layouts.get(i).cloned().unwrap_or_default();
                if let (Some(part), Some(mon)) = (layout.get(j), monitor::of_window(h)) {
                    let at = part.of(mon.work);
                    let others = layout.iter().enumerate().filter(|(k, _)| *k != j);
                    let free: Vec<PxRect> = others
                        .map(|(_, p)| p.of(mon.work))
                        .filter(|r| !arrange::overlap(*r, at))
                        .collect();
                    self.put_window(h, at, mon.work);
                    h.activate();
                    self.offer(win, h, mon.work, free);
                }
            }
            snap_layouts::CLOSED => {
                if let Some(h) = self.snapping.target.take() {
                    h.activate();
                }
            }
            snap_assist::PICKED => {
                let Some(h) = Hwnd::from_param(m.wparam).filter(|h| h.is_window()) else {
                    return true;
                };
                if self.snapping.free.is_empty() {
                    return true;
                }
                let at = self.snapping.free.remove(0);
                let (work, free) = (self.snapping.work, core::mem::take(&mut self.snapping.free));
                self.put_window(h, at, work);
                h.activate();
                self.offer(win, h, work, free);
            }
            snap_assist::CLOSED => {
                self.snapping.free.clear();
                // The window that was put somewhere has the keyboard again, unless the user
                // went elsewhere.
                let ours = crow_win32::hwnd::foreground()
                    .is_none_or(|h| h.process_id() == Some(std::process::id()));
                if let Some(h) = self.snapping.put.take().filter(|_| ours) {
                    h.activate();
                }
            }
            _ => return false,
        }
        true
    }

    /// Moves a window so that what is seen of it is at `at`.
    pub(crate) fn put_window(&mut self, h: Hwnd, at: PxRect, work: PxRect) {
        let Some(window) = h.rect() else { return };
        let mut frame = dwm::frame_bounds(h).unwrap_or(window);
        if h.is_maximized() {
            frame = snap::unmaximized(window, frame);
        }
        if h.is_minimized() {
            // Its borders aren't known: as it comes back, it is put once more.
            h.restore();
            h.move_to(at);
        } else {
            if h.is_maximized() {
                if let Some((r, _)) = h.restored_rect() {
                    self.snap_restore.insert(h, r);
                }
                h.restore();
            } else if !self.snapping.groups.place(h).is_some_and(|at| there(h, at)) {
                self.snap_restore.insert(h, window);
            }
            h.move_to(snap::outer(at, window, frame));
        }
        self.was_put(h, at, work);
    }

    /// A window was put at `at`: it is beside the others that were put there.
    fn was_put(&mut self, h: Hwnd, at: PxRect, work: PxRect) {
        let groups = &mut self.snapping.groups;
        groups.put(h, at, work, there);
    }

    /// Whether the window, whose visible frame was at `frame`, had been put there.
    pub(crate) fn was_put_at(&self, h: Hwnd, frame: PxRect) -> bool {
        let at = self.snapping.groups.place(h);
        at.is_some_and(|at| arrange::close(at, frame))
    }

    /// A window that was put somewhere (its frame at `from`) was dragged away from there: it
    /// is as large again as it was before.
    pub(crate) fn let_go(&mut self, h: Hwnd, from: Option<PxRect>) {
        let away = from.is_some_and(|at| !there(h, at));
        if !away || !self.settings.snap || h.is_maximized() || h.is_hung() {
            return;
        }
        let (Some(now), Some((x, _))) = (h.rect(), monitor::cursor()) else {
            return;
        };
        if let Some(before) = self.snap_restore.remove(&h) {
            h.move_to(snap::let_go(now, before, x));
        }
    }

    /// Win+arrow or dragging put a window into a half or a quarter, or into a part of a
    /// layout that has more.
    pub(crate) fn snapped_to(&mut self, h: Hwnd, zone: Zone, work: PxRect, more: Vec<PxRect>) {
        self.was_put(h, zone.rect(work), work);
        let mut free = arrange::rest(zone, work);
        free.extend(more);
        if let Some(dock) = crate::multitask::dock() {
            self.offer(dock, h, work, free);
        }
    }

    /// Offers the other windows for the first part that is free (not where one was put
    /// already).
    fn offer(&mut self, win: Win, h: Hwnd, work: PxRect, free: Vec<PxRect>) {
        if let Some((w, _, _)) = &self.snapping.assist {
            w.win().post(snap_assist::HIDE, 0, 0);
        }
        if !self.settings.snap_assist {
            return;
        }
        let entries = self.dock.list.entries.iter();
        let shown: Vec<Hwnd> = entries
            .map(|e| e.hwnd)
            .filter(|o| *o != h && !o.is_minimized() && !o.is_hung() && o.can_resize())
            .collect();
        let groups = &self.snapping.groups;
        let taken: Vec<(Hwnd, PxRect)> = shown
            .iter()
            .filter_map(|o| Some((*o, groups.place(*o)?)))
            .filter(|(o, at)| there(*o, *at))
            .collect();
        let free: Vec<PxRect> = free
            .into_iter()
            .filter(|f| !taken.iter().any(|(_, t)| arrange::overlap(*t, *f)))
            .collect();
        let used = |o: &Hwnd| core::cmp::Reverse(self.dock.apps.last_used(*o));
        let on_it = |o: &Hwnd| {
            taken
                .iter()
                .any(|(t, at)| t == o && arrange::overlap(*at, work))
        };
        let mut windows: Vec<Hwnd> = shown.iter().copied().filter(|o| !on_it(o)).collect();
        windows.sort_by_key(used);
        let Some(area) = free.first().copied().filter(|_| !windows.is_empty()) else {
            self.snapping.free.clear();
            return;
        };
        if self.snapping.assist.is_none() {
            let made = create_panel(
                "CrowShell.SnapAssist",
                "CrowShell snap assist",
                snap_assist::Assist::new,
            );
            match made {
                Ok(a) => self.snapping.assist = Some(a),
                Err(e) => eprintln!("snap assist unavailable: {e}"),
            }
        }
        let Some((w, _, mailbox)) = &self.snapping.assist else {
            return;
        };
        *mailbox.borrow_mut() = Some(snap_assist::Request {
            area,
            windows,
            reply_to: win,
        });
        w.win().post(snap_assist::SHOW, 0, 0);
        (self.snapping.free, self.snapping.work) = (free, work);
        self.snapping.put = Some(h);
    }

    /// Win and an arrow, with quarters: whether it took the window to one or from one.
    pub(crate) fn snap_quarter(&mut self, h: Hwnd, a: Action, work: PxRect) -> bool {
        if !self.settings.snap_quarters || h.is_maximized() {
            return false;
        }
        let arrow = match a {
            Action::SnapLeft => Arrow::Left,
            Action::SnapRight => Arrow::Right,
            Action::SnapUp => Arrow::Up,
            _ => Arrow::Down,
        };
        let from = frame_of(h).and_then(|f| arrange::zone_of(f, work));
        let Some(to) = from.and_then(|z| arrange::quarter(z, arrow)) else {
            return false;
        };
        let restore = self.snap_restore.get(&h).copied();
        self.put_window(h, to.rect(work), work);
        if let Some(r) = restore {
            self.snap_restore.insert(h, r);
        }
        self.snapped_to(h, to, work, Vec::new());
        true
    }

    /// A window was resized with the mouse: those that were put beside it give way.
    pub(crate) fn resized(&mut self, h: Hwnd, old: PxRect) {
        let Some(at) = self.snapping.groups.place(h) else {
            return;
        };
        let Some(new) = frame_of(h) else { return };
        if !self.settings.snap_resize || !arrange::close(at, old) {
            return;
        }
        let mut others = self.snapping.groups.beside(h);
        others.retain(|(o, at)| there(*o, *at) && !o.is_hung());
        for (o, r) in arrange::give_way(old, new, &others, LEAST) {
            if let (Some(window), Some(frame)) = (o.rect(), frame_of(o)) {
                o.move_to(snap::outer(r, window, frame));
                self.snapping.groups.moved(o, r);
            }
        }
        self.snapping.groups.moved(h, new);
    }

    /// A window came to the front: those that were put beside it come too.
    pub(crate) fn group_comes(&mut self, h: Hwnd) {
        if !self.settings.snap_groups {
            return;
        }
        let groups = &self.snapping.groups;
        if !groups.place(h).is_some_and(|at| there(h, at)) {
            return;
        }
        for (o, at) in groups.beside(h) {
            if there(o, at) && !self.multitask.is_away(o) {
                otherwin::put_behind(o, h);
            }
        }
    }

    /// Remembers where windows are, for displays that go and come back.
    pub(crate) fn note_places(&mut self) {
        if !self.settings.remember_places || self.measure.is_some() {
            return;
        }
        let (names, all) = display_names();
        if names.is_empty() {
            return;
        }
        let spot = |h: Hwnd| {
            let on = monitor::of_window(h)?.monitor;
            let m = all.iter().find(|m| m.rects.monitor == on)?;
            let r = match h.is_maximized() {
                true => h.restored_rect()?.0,
                false => h.rect()?,
            };
            Some(Spot {
                display: m.name.clone(),
                at: PxRect {
                    left: r.left - on.left,
                    top: r.top - on.top,
                    right: r.right - on.left,
                    bottom: r.bottom - on.top,
                },
                maximized: h.is_maximized(),
                pid: h.process_id()?,
            })
        };
        let entries = self.dock.list.entries.iter().map(|e| e.hwnd);
        let now = entries
            .filter(|h| !h.is_minimized())
            .filter_map(|h| Some((h, spot(h)?)))
            .collect();
        let settled = self.snapping.places.note(names, now);
        if let Some(dock) = crate::multitask::dock().filter(|_| !settled) {
            dock.set_timer(TIMER_PLACES, PLACES_MS);
        }
    }

    /// Displays came or went.
    pub(crate) fn displays_changed(&mut self, win: Win) {
        if self.settings.remember_places && self.measure.is_none() {
            self.snapping.places.changed(&display_names().0);
            win.kill_timer(TIMER_PLACES);
            win.set_timer(TIMER_PLACES, PLACES_MS);
        }
    }

    pub(crate) fn displays_settled(&mut self, win: Win) {
        win.kill_timer(TIMER_PLACES);
        let (names, all) = display_names();
        for (h, s) in self.snapping.places.settle(&names) {
            let Some(m) = all.iter().find(|m| m.name == s.display) else {
                continue;
            };
            let same = h.is_window() && h.process_id() == Some(s.pid);
            if !same || h.is_minimized() || h.is_hung() {
                continue;
            }
            let on = m.rects.monitor;
            let at = PxRect {
                left: s.at.left + on.left,
                top: s.at.top + on.top,
                right: s.at.right + on.left,
                bottom: s.at.bottom + on.top,
            };
            if h.is_maximized() {
                h.restore();
            }
            h.move_to(at);
            if s.maximized {
                h.maximize();
            }
        }
    }
}
