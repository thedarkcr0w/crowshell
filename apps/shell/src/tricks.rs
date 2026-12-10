//! What people had tools for in Windows XP: a window kept on top, rolled up to its title bar,
//! made see-through, or hidden in the tray. From the menu of a window's preview (right
//! button), and with `windows.extras` by keys: Win+Ctrl+T, Win+Ctrl+R, Win+Ctrl+H, and
//! Ctrl+Alt+wheel over a title bar.
//!
//! Everything is undone when the dock ends. What it did is also kept in
//! `%LOCALAPPDATA%\CrowShell\window-tricks`, so a dock that crashed is cleaned up after by the
//! next one.

use std::path::PathBuf;

use crow_ui::menu::Entry;
use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::{Hwnd, PxRect, Win, otherwin};

use crate::{App, osd};

/// Menu items.
const TOP: usize = 5000;
const ROLL: usize = 5001;
const HIDE: usize = 5002;
const CLOSE: usize = 5003;
/// `FADE + index` into [`FADES`].
const FADE: usize = 5010;
const END: usize = 5030;

/// How much of a window shows, in percent.
const FADES: [u8; 5] = [100, 85, 70, 55, 40];
/// A step of the wheel, and the least that stays.
const STEP: i32 = 8;
const LEAST: i32 = 25;

const KEY_TOP: i32 = 20;
const KEY_ROLL: i32 = 21;
const KEY_HIDE: i32 = 22;

/// One window that something was done to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Done {
    hwnd: Hwnd,
    pid: u32,
    on_top: bool,
    /// Its size from before it was rolled up.
    rolled: Option<(i32, i32)>,
    /// How much shows, in percent, and whether the window was an ordinary one before.
    faded: Option<(u8, bool)>,
    hidden: bool,
}

#[derive(Default)]
pub struct Tricks {
    done: Vec<Done>,
    /// The window the open menu is about.
    target: Option<Hwnd>,
    keys: Vec<HotKey>,
}

fn file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("window-tricks"),
    )
}

impl Done {
    fn of(hwnd: Hwnd) -> Option<Self> {
        Some(Self {
            hwnd,
            pid: hwnd.process_id()?,
            on_top: false,
            rolled: None,
            faded: None,
            hidden: false,
        })
    }

    fn nothing(&self) -> bool {
        !self.on_top && self.rolled.is_none() && self.faded.is_none() && !self.hidden
    }

    /// handle, process, on top, width, height, shown percent, was plain, hidden.
    fn to_line(self) -> String {
        let (w, h) = self.rolled.unwrap_or((0, 0));
        let (f, plain) = self.faded.unwrap_or((0, false));
        format!(
            "{} {} {} {w} {h} {f} {} {}\n",
            self.hwnd.to_param(),
            self.pid,
            u8::from(self.on_top),
            u8::from(plain),
            u8::from(self.hidden)
        )
    }

    fn parse(line: &str) -> Option<Self> {
        let n: Vec<i64> = line
            .split_whitespace()
            .map(|x| x.parse().ok())
            .collect::<Option<_>>()?;
        let [hwnd, pid, on_top, w, h, f, plain, hidden] = n.as_slice() else {
            return None;
        };
        Some(Self {
            hwnd: Hwnd::from_param(*hwnd as usize)?,
            pid: *pid as u32,
            on_top: *on_top != 0,
            rolled: (*w > 0).then_some((*w as i32, *h as i32)),
            faded: (*f > 0).then_some((*f as u8, *plain != 0)),
            hidden: *hidden != 0,
        })
    }

    /// Makes the window as it was. Waits for it where it must: on a worker thread.
    fn undo(self) {
        // The handle may be another window's by now.
        if !self.hwnd.is_window() || self.hwnd.process_id() != Some(self.pid) {
            return;
        }
        if let Some(size) = self.rolled {
            unroll(self.hwnd, size);
        }
        if self.on_top {
            otherwin::set_on_top(self.hwnd, false);
        }
        if self.hidden {
            self.hwnd.show_restored();
        }
        if let Some((_, plain)) = self.faded {
            otherwin::clear_opacity(self.hwnd, plain);
        }
    }
}

/// The window's size again, where it is now.
fn unroll(h: Hwnd, (w, height): (i32, i32)) {
    if let Some(r) = h.rect() {
        h.move_to(PxRect {
            right: r.left + w,
            bottom: r.top + height,
            ..r
        });
    }
}

/// Undoes what a dock that crashed did.
pub fn clean_up() {
    let Some(f) = file() else { return };
    let Ok(text) = std::fs::read_to_string(&f) else {
        return;
    };
    let _ = std::fs::remove_file(&f);
    let left: Vec<Done> = text.lines().filter_map(Done::parse).collect();
    if !left.is_empty() {
        undo_all(left);
    }
}

/// On a thread of its own: a window may not answer.
fn undo_all(list: Vec<Done>) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("window-tricks".into())
        .spawn(move || list.into_iter().for_each(Done::undo))
        .ok()
}

impl Tricks {
    fn save(&self) {
        let Some(f) = file() else { return };
        if self.done.is_empty() {
            let _ = std::fs::remove_file(f);
            return;
        }
        let text: String = self.done.iter().map(|d| d.to_line()).collect();
        if let Err(e) = std::fs::write(f, text) {
            eprintln!("window tricks not kept: {e}");
        }
    }

    fn get(&self, h: Hwnd) -> Option<&Done> {
        self.done.iter().find(|d| d.hwnd == h)
    }

    /// Changes what is noted about a window, and keeps it.
    fn note(&mut self, h: Hwnd, f: impl FnOnce(&mut Done)) {
        self.done
            .retain(|d| d.hwnd.is_window() && d.hwnd.process_id() == Some(d.pid));
        let i = match self.done.iter().position(|d| d.hwnd == h) {
            Some(i) => i,
            None => {
                let Some(d) = Done::of(h) else { return };
                self.done.push(d);
                self.done.len() - 1
            }
        };
        f(&mut self.done[i]);
        self.done.retain(|d| !d.nothing());
        self.save();
    }

    /// The windows hidden in the tray that are still there.
    pub fn hidden(&self) -> Vec<Hwnd> {
        self.done
            .iter()
            .filter(|d| d.hidden && d.hwnd.is_window() && !d.hwnd.is_visible())
            .map(|d| d.hwnd)
            .collect()
    }
}

impl App {
    /// Registers the keys, or gives them back.
    pub(crate) fn apply_tricks(&mut self, win: Win) {
        let on = self.settings.window_extras && self.measure.is_none();
        crow_win32::winkey::set_extras(on);
        if on != self.tricks.keys.is_empty() {
            return;
        }
        self.tricks.keys.clear();
        if !on {
            return;
        }
        let mods = Mods {
            ctrl: true,
            win: true,
            ..Default::default()
        };
        for (id, key) in [(KEY_TOP, b'T'), (KEY_ROLL, b'R'), (KEY_HIDE, b'H')] {
            match HotKey::register(win, id, mods, key.into()) {
                Ok(k) => self.tricks.keys.push(k),
                Err(e) => eprintln!("Win+Ctrl+{} unavailable: {e}", key as char),
            }
        }
    }

    /// One of the keys; returns whether it was.
    pub(crate) fn trick_key(&mut self, win: Win, id: usize) -> bool {
        let Some(h) = self.dock.list.foreground else {
            return false;
        };
        let ours = [KEY_TOP, KEY_ROLL, KEY_HIDE].map(|k| k as usize);
        if !ours.contains(&id) {
            return false;
        }
        if !self.dock.list.entries.iter().any(|e| e.hwnd == h) {
            return true;
        }
        if id == ours[0] {
            let on = self.toggle_on_top(h);
            let title = if on { "On top" } else { "No longer on top" };
            self.say(win, '\u{E718}', title, h);
        } else if id == ours[1] {
            self.toggle_roll(h);
        } else {
            self.hide_in_tray(win, h);
        }
        true
    }

    fn say(&self, win: Win, glyph: char, title: &str, h: Hwnd) {
        let notice = osd::Content::Notice(glyph, title.into(), h.title());
        self.show_osd(win, notice);
    }

    fn toggle_on_top(&mut self, h: Hwnd) -> bool {
        let on = !otherwin::is_on_top(h);
        otherwin::set_on_top(h, on);
        self.tricks.note(h, |d| d.on_top = on);
        on
    }

    fn toggle_roll(&mut self, h: Hwnd) {
        if let Some(size) = self.tricks.get(h).and_then(|d| d.rolled) {
            unroll(h, size);
            self.tricks.note(h, |d| d.rolled = None);
            return;
        }
        let (Some(r), Some(frame)) = (h.rect(), crow_win32::dwm::frame_bounds(h)) else {
            return;
        };
        if h.is_maximized() || h.is_minimized() || !h.has_caption() {
            return;
        }
        let dpi = Win::dpi_of(h);
        let bottom = otherwin::title_bottom(frame, dpi) + (r.bottom - frame.bottom);
        if bottom < r.bottom {
            otherwin::force_rect(h, PxRect { bottom, ..r });
            self.tricks
                .note(h, |d| d.rolled = Some((r.width(), r.height())));
        }
    }

    pub(crate) fn hide_in_tray(&mut self, win: Win, h: Hwnd) {
        // Noted first: a window that is hidden and forgotten could not be brought back.
        self.tricks.note(h, |d| d.hidden = true);
        otherwin::hide(h);
        self.say(win, '\u{E70E}', "In the tray (click ^)", h);
    }

    /// Shows a window that was hidden in the tray.
    pub(crate) fn bring_back(&mut self, h: Hwnd) {
        h.show_restored();
        h.activate();
        self.tricks.note(h, |d| d.hidden = false);
    }

    fn fade(&mut self, h: Hwnd, percent: u8) {
        let before = self.tricks.get(h).and_then(|d| d.faded);
        let plain = before.map_or_else(|| !otherwin::is_layered(h), |b| b.1);
        let faded = (percent < 100).then_some((percent, plain));
        self.tricks.note(h, |d| d.faded = faded);
        let alpha = (u32::from(percent) * 255 / 100) as u8;
        let work = move || match faded {
            Some(_) => {
                otherwin::set_opacity(h, alpha);
            }
            None => otherwin::clear_opacity(h, plain),
        };
        if let Err(e) = std::thread::Builder::new()
            .name("window-fade".into())
            .spawn(work)
        {
            eprintln!("window not faded: {e}");
        }
    }

    /// Ctrl+Alt and the wheel over a window's title bar.
    pub(crate) fn fade_step(&mut self, h: Hwnd, more: bool) {
        let now = self
            .tricks
            .get(h)
            .and_then(|d| d.faded)
            .map_or(100, |f| i32::from(f.0));
        let next = (now + if more { STEP } else { -STEP }).clamp(LEAST, 100);
        if next != now {
            self.fade(h, next as u8);
        }
    }

    /// What can be done with a window, for a menu.
    pub(crate) fn trick_entries(&mut self, h: Hwnd) -> Vec<Entry> {
        self.tricks.target = Some(h);
        let d = self.tricks.get(h).copied();
        let check = |id, glyph, label: &str, checked| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked,
            enabled: true,
        };
        let shown = d.and_then(|d| d.faded).map_or(100, |f| f.0);
        let fades = FADES
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let label = match f {
                    100 => "Not see-through".to_string(),
                    f => format!("{f} %"),
                };
                check(FADE + i, ' ', &label, shown == *f)
            })
            .collect();
        let rolled = d.is_some_and(|d| d.rolled.is_some());
        vec![
            check(TOP, '\u{E718}', "Always on top", otherwin::is_on_top(h)),
            check(ROLL, '\u{E70E}', "Rolled up", rolled),
            Entry::Sub {
                glyph: '\u{E81E}',
                picture: None,
                label: "See-through".into(),
                entries: fades,
            },
            check(HIDE, '\u{E921}', "Hide in the tray", false),
        ]
    }

    /// The menu of one window, from its preview.
    pub(crate) fn window_menu(&mut self, win: Win, h: Hwnd) {
        let Some(anchor) = self
            .dock
            .apps
            .items
            .iter()
            .position(|a| a.windows.contains(&h))
            .and_then(|i| self.layout(win).apps.get(i).copied())
        else {
            return;
        };
        let mut title = h.title();
        if title.chars().count() > 40 {
            title = title.chars().take(38).chain("…".chars()).collect();
        }
        let mut entries = vec![Entry::Header(title)];
        entries.extend(self.trick_entries(h));
        entries.push(Entry::Separator);
        entries.push(Entry::Item {
            id: CLOSE,
            glyph: '\u{E8BB}',
            label: "Close".into(),
            danger: true,
        });
        self.hide_preview(win);
        self.open_menu(win, anchor, entries);
    }

    /// Whether a picked item was one of these, and then does it.
    pub(crate) fn trick_pick(&mut self, win: Win, id: usize) -> bool {
        if !(TOP..END).contains(&id) {
            return false;
        }
        let Some(h) = self.tricks.target.take().filter(|h| h.is_window()) else {
            return true;
        };
        match id {
            TOP => {
                self.toggle_on_top(h);
            }
            ROLL => self.toggle_roll(h),
            HIDE => self.hide_in_tray(win, h),
            CLOSE => h.request_close(),
            _ => {
                if let Some(f) = id.checked_sub(FADE).and_then(|i| FADES.get(i)) {
                    self.fade(h, *f);
                }
            }
        }
        true
    }

    /// The dock ends: every window is as it was.
    pub(crate) fn undo_tricks(&mut self) {
        self.tricks.keys.clear();
        crow_win32::winkey::set_extras(false);
        let done = core::mem::take(&mut self.tricks.done);
        if done.is_empty() {
            return;
        }
        let Some(t) = undo_all(done) else { return };
        // Not for long: a window that does not answer keeps the dock here.
        for _ in 0..20 {
            if t.is_finished() {
                self.tricks.save(); // nothing is left to clean up
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_done_is_kept() {
        let mut d = Done {
            hwnd: Hwnd::from_param(0x1234).unwrap(),
            pid: 99,
            on_top: true,
            rolled: Some((800, 600)),
            faded: Some((70, true)),
            hidden: false,
        };
        assert_eq!(Done::parse(&d.to_line()), Some(d));
        d.rolled = None;
        d.faded = None;
        d.hidden = true;
        assert_eq!(Done::parse(&d.to_line()), Some(d));
        assert_eq!(Done::parse("1 2 three"), None);
        assert_eq!(Done::parse("0 0 0 0 0 0 0 0"), None);
    }
}
