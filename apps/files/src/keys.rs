//! The keys of Explorer's that are not about the list: the filter field (Ctrl+F, Ctrl+E, F3),
//! tabs (Ctrl+1 to 9, Ctrl+Shift+T), selecting (Ctrl+Shift+A nothing, Ctrl+Shift+I the
//! others), views (Ctrl+Shift+1 to 8), Ctrl+Y, F11 and the like; and
//! the path bar's Enter.

use std::path::PathBuf;

use crow_ui::menu;
use crow_win32::msg::{self, *};
use crow_win32::{Win, copying, dpi, files, shell};

use crate::fileops::{self, Undo};
use crate::options::ViewMode;
use crate::{App, Hit, Model, Nav, folder_label, goto, open_terminal, pathbar, tick};

const VK_F3: u16 = 0x72;
const VK_F11: u16 = 0x7A;

/// The views of Ctrl+Shift+1 to 8, as Explorer counts them. There are no small icons here.
const VIEWS: [ViewMode; 8] = [
    ViewMode::ExtraLarge,
    ViewMode::Large,
    ViewMode::Medium,
    ViewMode::List,
    ViewMode::List,
    ViewMode::Details,
    ViewMode::Tiles,
    ViewMode::Content,
];

// The menu of a tab.
const MI_TAB_AGAIN: usize = 48;
const MI_TAB_WINDOW: usize = 49;
const MI_TAB_CLOSE: usize = 50;
const MI_TAB_OTHERS: usize = 51;
const MI_TAB_BACK: usize = 52;

/// Folders before and after, in a menu.
pub const MI_PAST: usize = 520;
const PAST_MOST: usize = 20;

impl App {
    /// Whether a key was one of these.
    pub(crate) fn shortcut(&mut self, win: Win, k: u16) -> bool {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        // On the desktop, too.
        match (ctrl, shift) {
            (true, false) if k == b'Y' as u16 => return self.redo(win),
            (true, false) if k == VK_INSERT.0 => {
                self.copy_selection(win, false);
                return true;
            }
            (false, true) if k == VK_INSERT.0 => {
                self.paste(win);
                return true;
            }
            (true, true) if k == b'A' as u16 && !self.model.searching => {
                self.model.select_none();
                win.invalidate();
                return true;
            }
            (true, true) if k == b'I' as u16 && !self.model.searching => {
                self.model.invert_selection();
                win.invalidate();
                return true;
            }
            _ => {}
        }
        if self.model.desktop {
            return false;
        }
        if self.model.searching && self.search_key(win, k) {
            return true;
        }
        // Text goes to where one is typing.
        if ctrl
            && !shift
            && k == b'V' as u16
            && !self.model.query.is_empty()
            && crow_win32::clipboard::get_files(win).is_none()
        {
            return self.search_key(win, k);
        }
        let digit = (b'1' as u16..=b'9' as u16).contains(&k);
        let n = k.wrapping_sub(b'1' as u16) as usize;
        match (ctrl, shift) {
            (true, false) if k == b'F' as u16 || k == b'E' as u16 => self.model.begin_search(),
            (false, false) if k == VK_F3 => self.model.begin_search(),
            (true, false) if k == b'R' as u16 => self.navigate(win, Model::refresh),
            (true, true) if k == b'T' as u16 => {
                if let Some(dir) = self.model.closed.pop() {
                    self.navigate(win, |m| m.new_tab(dir, true));
                }
            }
            (true, true) if digit && n < VIEWS.len() => self.model.set_view(VIEWS[n]),
            (true, false) if digit => {
                let last = self.model.tabs.len() - 1;
                let i = if n == 8 { last } else { n };
                if i <= last {
                    self.navigate(win, |m| m.switch_tab(i));
                }
            }
            (false, false) if k == VK_F11 => {
                match self.full.take() {
                    Some(p) => win.leave_fullscreen(&p),
                    None => self.full = win.enter_fullscreen(),
                };
            }
            _ => return false,
        }
        win.invalidate();
        true
    }

    /// A key while the filter field has the keyboard.
    fn search_key(&mut self, win: Win, k: u16) -> bool {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        match k {
            // Into the list, or away from the field.
            _ if k == VK_UP.0 || k == VK_DOWN.0 => {
                self.model.searching = false;
                return false;
            }
            _ if k == VK_ESCAPE.0 => {
                self.model.searching = false;
                win.invalidate();
                return false;
            }
            _ if k == VK_TAB.0 && !ctrl => {
                self.model.searching = false;
                if self.model.selected.is_none() && !self.model.view.is_empty() {
                    self.model.select_only(0);
                }
            }
            _ if ctrl && k == b'V' as u16 || shift && k == VK_INSERT.0 => {
                if let Some(t) = crow_win32::clipboard::get_text(win) {
                    for c in pathbar::clean_paste(&t).chars() {
                        self.model.type_query(c);
                    }
                }
            }
            _ if ctrl && k == b'C' as u16 && !self.model.query.is_empty() => {
                let _ = crow_win32::clipboard::set_text(win, &self.model.query);
            }
            // Nothing is done to files from here. (What Backspace does comes as a character.)
            _ if ctrl && [b'X' as u16, b'Z' as u16, b'A' as u16].contains(&k) => {}
            _ if k == VK_DELETE.0 || k == VK_BACK.0 => {}
            _ => return false,
        }
        win.invalidate();
        true
    }

    /// The preview pane, or not.
    pub(crate) fn toggle_preview(&mut self, win: Win) {
        self.model.preview_on = !self.model.preview_on;
        self.model.preview = None;
        // For the next window, too.
        self.model.options.preview = self.model.preview_on;
        if self.remembers
            && let Err(e) = self.model.options.save()
        {
            eprintln!("the preview pane isn't kept: {e}");
        }
        win.invalidate();
    }

    /// Enter in the path bar. Where it leads is found out on a thread when that means asking
    /// a network share or a drive that may keep one waiting (20 s for a share that is gone).
    pub(crate) fn go_to_typed(&mut self, win: Win, text: &str) {
        let here = self.model.cwd.clone();
        if !goto::is_far(text, &here) {
            return self.went(win, text, goto::resolve(text, &here));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let t = text.to_string();
        let spawned = std::thread::Builder::new()
            .name("files-goto".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let to = goto::resolve(&t, &here);
                if tx.send((t, here, to)).is_ok() {
                    win.post(crate::GOTO_READY, 0, 0);
                }
            });
        match spawned {
            Ok(_) => {
                self.going = Some(rx);
                self.model.note = Some(("Looking for it…".into(), false));
            }
            Err(e) => self.model.note = Some((format!("Can't look for it: {e}"), true)),
        }
        win.invalidate();
    }

    /// Goes where what was typed leads.
    pub(crate) fn went(&mut self, win: Win, text: &str, to: Option<goto::To>) {
        let here = self.model.cwd.clone();
        let done = match to {
            None => {
                let t = text.trim().trim_matches('"');
                if t.is_empty() {
                    return;
                }
                self.model.note = Some((format!("Can't find \u{201C}{t}\u{201D}"), true));
                win.invalidate();
                return;
            }
            Some(goto::To::Folder(p)) => {
                self.model.unreadable = None;
                self.model.typed.remember(text);
                self.navigate(win, |m| m.open_dir(p, true));
                return;
            }
            Some(goto::To::Open(t)) => shell::open(&t).map_err(|e| (t, e)),
            Some(goto::To::Terminal(name)) => {
                open_terminal(&here, Some(&name)).map_err(|e| (name, e))
            }
            Some(goto::To::Run(program, args)) => {
                shell::run_in(&program, &args, &here).map_err(|e| (program, e))
            }
        };
        match done {
            Ok(()) => {
                self.model.typed.remember(text);
                self.model.path_edit = None;
            }
            Err((what, e)) => {
                let t = format!("Can't open \u{201C}{what}\u{201D}: {}", e.message().trim());
                self.model.note = Some((t, true));
            }
        }
        win.invalidate();
    }

    /// Ctrl+Y: does again what was undone.
    fn redo(&mut self, win: Win) -> bool {
        let at = self.model.undo.len();
        // What was done since can't have anything done again before it.
        let last = self.model.redo.pop().filter(|(n, _)| *n == at);
        win.invalidate();
        let Some((_, u)) = last else {
            self.model.redo.clear();
            self.model.note = Some(("Nothing to do again".into(), false));
            return true;
        };
        match u {
            Undo::Rename { from, to } => match fileops::rename(&from, &to) {
                Ok(()) => {
                    self.model.desk.renamed(&from, &to);
                    let t = format!("Renamed to {}", fileops::file_name(&to));
                    self.model.reload();
                    self.model.select_path(&to);
                    self.model.note = Some((t, false));
                    self.model.undo.push(Undo::Rename { from, to });
                }
                Err(e) => {
                    let t = format!("Can't rename it again: {}", copying::words(&e));
                    self.model.note = Some((t, true));
                }
            },
            Undo::Recycled(t) => {
                let items = t.items.into_iter().map(|i| i.0).collect();
                self.submit(win, files::FileOp::Recycle, items, None, true);
            }
            Undo::Moved { items, back_to } => {
                let dest = items.first().and_then(|p| p.parent());
                let dest = dest.map(PathBuf::from);
                let items = items.iter().filter_map(|p| p.file_name());
                let items = items.map(|n| back_to.join(n)).collect();
                self.submit(win, files::FileOp::Move, items, dest, true);
            }
            _ => {}
        }
        true
    }

    /// The menu of a tab, at a point of the window (pixels).
    pub(crate) fn tab_menu(&mut self, win: Win, (x, y): (i32, i32), i: usize) {
        let item = |id, glyph, label: &str| menu::Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let mut entries = vec![
            item(MI_TAB_AGAIN, '\u{E8C8}', "Duplicate tab"),
            item(MI_TAB_WINDOW, '\u{E8A7}', "Move to a new window"),
            menu::Entry::Separator,
            item(MI_TAB_CLOSE, '\u{E711}', "Close tab"),
        ];
        if self.model.tabs.len() > 1 {
            entries.push(item(MI_TAB_OTHERS, '\u{E711}', "Close the other tabs"));
        } else {
            entries.remove(1);
        }
        if !self.model.closed.is_empty() {
            entries.push(menu::Entry::Separator);
            entries.push(item(MI_TAB_BACK, '\u{E7A7}', "Open the closed tab again"));
        }
        self.tab_asked = i;
        let at = win.client_to_screen(x, y);
        self.show_menu(win, entries, at, menu::Placement::AtCursor);
    }

    /// A tab is dragged along the others: they make room. Whether one is.
    pub(crate) fn drag_tab(&mut self, win: Win, (x, y): (f32, f32)) -> bool {
        let Some(Hit::Tab(i)) = self.down else {
            return false;
        };
        let m = &mut self.model;
        let (rects, _) = m.tab_rects(Self::size(win));
        let Some(own) = rects.get(i) else {
            return false;
        };
        let near = (y - own.y - own.h / 2.0).abs() < 2.0 * own.h;
        let to = rects.iter().position(|r| (r.x..r.right()).contains(&x));
        if let Some(to) = to.filter(|to| near && *to != i) {
            m.move_tab(i, to);
            self.down = Some(Hit::Tab(to));
            win.invalidate();
        }
        true
    }

    /// The button goes up with a tab: out of the window, it gets one of its own. Whether it
    /// did.
    pub(crate) fn drop_tab(&mut self, win: Win, (x, y): (f32, f32)) -> bool {
        let Some(Hit::Tab(i)) = self.down else {
            return false;
        };
        win.release_capture();
        let (w, h) = Self::size(win);
        const FAR: f32 = 30.0;
        let out = x < -FAR || y < -FAR || x > w + FAR || y > h + FAR;
        if !out || self.model.tabs.len() < 2 {
            return false;
        }
        self.down = None;
        self.tab_asked = i;
        self.on_tab_pick(win, MI_TAB_WINDOW)
    }

    /// A pick from that menu: whether it was one.
    pub(crate) fn on_tab_pick(&mut self, win: Win, id: usize) -> bool {
        let i = self.tab_asked;
        let m = &self.model;
        let Some(dir) = m.tabs.get(i).map(|t| match i == m.active {
            true => m.cwd.clone(),
            false => t.cwd.clone(),
        }) else {
            return false;
        };
        match id {
            MI_TAB_AGAIN => self.navigate(win, |m| m.new_tab(dir, true)),
            MI_TAB_WINDOW => {
                self.open_windows(Some(&dir));
                self.close_tab(win, i);
            }
            MI_TAB_CLOSE => self.close_tab(win, i),
            MI_TAB_OTHERS => {
                for k in (0..self.model.tabs.len()).rev().filter(|k| *k != i) {
                    self.model.close_tab(k);
                }
                self.navigate(win, |_| {});
            }
            MI_TAB_BACK => {
                if let Some(dir) = self.model.closed.pop() {
                    self.navigate(win, |m| m.new_tab(dir, true));
                }
            }
            _ => return false,
        }
        win.invalidate();
        true
    }

    /// The folders before this one, or after it, under the button.
    pub(crate) fn show_past(&mut self, win: Win, nav: Nav) {
        let m = &self.model;
        let all = if nav == Nav::Back {
            &m.back
        } else {
            &m.forward
        };
        if all.is_empty() {
            return;
        }
        let base = match nav {
            Nav::Back => MI_PAST,
            _ => MI_PAST + PAST_MOST,
        };
        let some = all.iter().rev().take(PAST_MOST).enumerate();
        let entries = some
            .map(|(i, p)| tick(base + i, &folder_label(p), false))
            .collect();
        let at = m
            .nav_buttons(Self::size(win))
            .into_iter()
            .find(|b| b.0 == nav);
        let r = at.map(|b| b.1).unwrap_or_default();
        let d = win.dpi();
        let at = (dpi::to_px(r.x, d), dpi::to_px(r.bottom() + 4.0, d));
        let at = win.client_to_screen(at.0, at.1);
        self.show_menu(win, entries, at, menu::Placement::AtCursor);
    }

    /// A pick from that menu: whether it was one.
    pub(crate) fn on_past_pick(&mut self, win: Win, id: usize) -> bool {
        let Some(i) = id.checked_sub(MI_PAST).filter(|i| *i < 2 * PAST_MOST) else {
            return false;
        };
        let (go, n): (fn(&mut Model), usize) = match i < PAST_MOST {
            true => (Model::go_back, i),
            false => (Model::go_forward, i - PAST_MOST),
        };
        self.navigate(win, |m| (0..=n).for_each(|_| go(m)));
        true
    }
}

impl Model {
    /// Puts a tab at another place among them.
    fn move_tab(&mut self, from: usize, to: usize) {
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        self.active = match self.active {
            a if a == from => to,
            a if from < a && a <= to => a - 1,
            a if to <= a && a < from => a + 1,
            a => a,
        };
    }

    /// The filter field has the keyboard.
    pub(crate) fn begin_search(&mut self) {
        self.searching = true;
        if let Some(p) = &mut self.pick {
            p.typing = false;
        }
    }

    /// For the tests.
    #[cfg(test)]
    fn tab_names(&self) -> Vec<String> {
        (0..self.tabs.len()).map(|i| self.tab_title(i)).collect()
    }

    /// One more character in the filter field.
    pub(crate) fn type_query(&mut self, c: char) {
        self.query.push(c);
        self.queried();
    }

    /// What is in the filter field has changed.
    pub(crate) fn queried(&mut self) {
        // (What is selected may not be among what is found.)
        self.selected = None;
        self.marked.clear();
        self.scroll = 0.0;
        // Typing again goes back to filtering the folder shown.
        if self.deep.take().is_some() {
            self.reload();
        }
        self.refresh_view();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_change_places() {
        let mut m = Model::empty().unwrap();
        m.cwd = "Z:\\a".into();
        for n in ["d", "c", "b"] {
            m.new_tab(format!("Z:\\{n}").into(), false);
        }
        assert_eq!(m.tab_names(), ["a", "b", "c", "d"]);
        m.move_tab(0, 2);
        assert_eq!((m.tab_names().concat(), m.active), ("bcad".into(), 2));
        m.move_tab(3, 0);
        assert_eq!((m.tab_names().concat(), m.active), ("dbca".into(), 3));
        m.move_tab(0, 1);
        assert_eq!((m.tab_names().concat(), m.active), ("bdca".into(), 3));
        m.move_tab(0, 3);
        assert_eq!((m.tab_names().concat(), m.active), ("dcab".into(), 2));
    }
}
