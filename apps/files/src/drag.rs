//! While something is dragged over the window: the list and the sidebar scroll at their edges,
//! and tabs, places and folders open when it stays on them. What is done with files that were
//! dropped, and what can be pasted besides files.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crow_ui::menu;
use crow_win32::dragdrop::{self, Dropped, Effect};
use crow_win32::msg::{self, *};
use crow_win32::{Win, clipboard, dpi, files};

use crate::{App, Hit, Model, SideLine, acts, archive, fileops, held, is_recycle_bin, phone};

/// Runs while something is dragged over the window.
pub const TIMER: usize = 82;
const TIMER_MS: u32 = 60;
/// So near an edge the list scrolls (DIPs), and so far at once.
const EDGE: f32 = 36.0;
const STEP: f32 = 22.0;
/// How long something is held over a tab, a place or a folder until that opens.
const TAB_WAIT: Duration = Duration::from_millis(700);
const PLACE_WAIT: Duration = Duration::from_millis(1100);
const FOLDER_WAIT: Duration = Duration::from_millis(1600);

/// What to do with what was dropped with the right button.
pub const MI_COPY_HERE: usize = 45;
pub const MI_MOVE_HERE: usize = 46;
pub const MI_LINK_HERE: usize = 47;

/// What something is being held over.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Held {
    Tab(usize),
    Place(PathBuf),
    Folder(PathBuf),
}

impl Held {
    fn wait(&self) -> Duration {
        match self {
            Held::Tab(_) => TAB_WAIT,
            Held::Place(_) => PLACE_WAIT,
            Held::Folder(_) => FOLDER_WAIT,
        }
    }
}

impl Model {
    /// What would open when something is held over a point for a while.
    fn springs(&self, size: (f32, f32), x: f32, y: f32) -> Option<Held> {
        if self.desktop || self.pick.is_some() {
            return None;
        }
        match self.hit(size, x, y)? {
            Hit::Tab(i) | Hit::TabClose(i) => (i != self.active).then_some(Held::Tab(i)),
            Hit::Side(i) => match self.sidebar.get(i)? {
                SideLine::Place(p) if p.path != self.cwd && !is_recycle_bin(&p.path) => {
                    let there = self.offline_at(&p.path).is_none();
                    there.then(|| Held::Place(p.path.clone()))
                }
                _ => None,
            },
            Hit::Crumb(i) => {
                let p = self.crumbs(size).into_iter().nth(i)?.1;
                (p != self.cwd).then_some(Held::Place(p))
            }
            Hit::Row(k) => {
                let e = &self.entries[*self.view.get(k)?];
                // What is dragged itself doesn't open.
                (e.is_dir && !self.is_sel(k)).then(|| Held::Folder(e.path.clone()))
            }
            _ => None,
        }
    }

    /// Scrolls what is under a point, if that is near an edge. Whether it did.
    fn scroll_at(&mut self, size: (f32, f32), x: f32, y: f32) -> bool {
        if self.desktop {
            return false;
        }
        let side = self.side_area(size);
        let t = self.table(size);
        let by = |top: f32, bottom: f32| match y {
            y if y < top || y > bottom => 0.0,
            y if y < top + EDGE => -STEP,
            y if y > bottom - EDGE => STEP,
            _ => 0.0,
        };
        if x < side.right() {
            let next = self.side_scroll + by(side.y, side.bottom());
            let next = next.clamp(0.0, self.side_max_scroll(size));
            std::mem::replace(&mut self.side_scroll, next) != next
        } else if (t.x..t.right()).contains(&x) && self.analysis.is_none() {
            let next = self.scroll + by(t.y, t.bottom());
            let next = next.clamp(0.0, self.max_scroll(size));
            std::mem::replace(&mut self.scroll, next) != next
        } else {
            false
        }
    }
}

impl App {
    /// Something is dragged over the window now.
    pub(crate) fn watch_drag(&mut self, win: Win) {
        if self.drop_state.borrow().over.is_some() {
            win.set_timer(TIMER, TIMER_MS);
        }
    }

    /// Now and then, as long as it is.
    pub(crate) fn drag_goes_on(&mut self, win: Win) {
        let over = self.drop_state.borrow().over;
        // (A program that ends in the middle doesn't say that it is over.)
        let held = [VK_LBUTTON, VK_RBUTTON].into_iter().any(msg::key_held);
        let Some((x, y)) = over.filter(|_| held) else {
            win.kill_timer(TIMER);
            self.drop_state.borrow_mut().over = None;
            self.held_over = None;
            return;
        };
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        let size = Self::size(win);
        if self.model.scroll_at(size, x, y) {
            self.held_over = None;
            win.invalidate();
            return;
        }
        let now = self.model.springs(size, x, y);
        match (now, &self.held_over) {
            (None, _) => self.held_over = None,
            (Some(a), Some((b, since))) if a == *b => {
                if since.elapsed() >= a.wait() {
                    self.held_over = None;
                    match a {
                        Held::Tab(i) => self.navigate(win, |m| m.switch_tab(i)),
                        Held::Place(p) | Held::Folder(p) => {
                            self.navigate(win, |m| m.open_dir(p, true));
                        }
                    }
                }
            }
            (Some(a), _) => self.held_over = Some((a, Instant::now())),
        }
    }

    /// Files were dropped here.
    pub(crate) fn dropped(&mut self, win: Win, d: Dropped) {
        if phone::is_phone(&d.folder) || archive::inside(&d.folder) {
            self.hold(&d, false);
            // What is dropped stays where it was.
            let dest = Some(d.folder);
            self.submit(win, fileops::Op::AddTo, d.paths, dest, false);
            return;
        }
        if acts::takes_files(&d.folder) {
            self.hold(&d, false);
            let op = match d.effect {
                Effect::Move => files::FileOp::Move,
                _ => files::FileOp::Copy,
            };
            let all = acts::Dropped { paths: d.paths, op };
            self.dropped_on(win, &d.folder, &all);
            return;
        }
        if is_recycle_bin(&d.folder) {
            self.hold(&d, false);
            self.submit(win, files::FileOp::Recycle, d.paths, None, true);
            return;
        }
        if self.model.desktop && d.folder == self.model.cwd {
            let dip = |px| dpi::to_dips(px, win.dpi());
            self.landing = Some((dip(d.at.0), dip(d.at.1)));
        }
        if d.ask {
            let (x, y) = d.at;
            // With the right button: what was meant?
            let item = |id, glyph, label: &str| menu::Entry::Item {
                id,
                glyph,
                label: label.into(),
                danger: false,
            };
            let mut entries = vec![
                item(MI_COPY_HERE, '\u{E8C8}', "Copy here"),
                item(MI_MOVE_HERE, '\u{E8DE}', "Move here"),
            ];
            if !d.paths.iter().any(|p| archive::is_ours(p)) {
                entries.push(item(MI_LINK_HERE, '\u{E71B}', "Create shortcuts here"));
            }
            entries.push(menu::Entry::Separator);
            entries.push(item(0, '\u{E711}', "Cancel"));
            self.asked = Some(d);
            let at = win.client_to_screen(x, y);
            self.menu_at = at;
            self.show_menu(win, entries, at, menu::Placement::AtCursor);
            return;
        }
        self.take_dropped(win, d);
    }

    /// The answer. Whether it was one.
    pub(crate) fn on_drop_pick(&mut self, win: Win, id: usize) -> bool {
        let effect = match id {
            MI_COPY_HERE => Effect::Copy,
            MI_MOVE_HERE => Effect::Move,
            MI_LINK_HERE => Effect::Link,
            _ => return false,
        };
        if let Some(d) = self.asked.take() {
            self.take_dropped(win, Dropped { effect, ..d });
        }
        true
    }

    /// Files whose program may delete them in a moment go when they were copied.
    fn hold(&mut self, d: &Dropped, moved: bool) {
        let of = held::Held::of(&d.paths, d.held.clone(), moved);
        self.held.extend(of);
    }

    fn take_dropped(&mut self, win: Win, d: Dropped) {
        let here = |p: &PathBuf| p.parent() == Some(d.folder.as_path());
        match d.effect {
            Effect::Link => self.make_shortcuts(win, &d.paths, &d.folder),
            // Where they are already.
            Effect::Move if d.paths.iter().all(here) => {}
            e => {
                let (op, moved) = match e {
                    Effect::Move => (files::FileOp::Move, true),
                    _ => (files::FileOp::Copy, false),
                };
                self.hold(&d, moved);
                self.submit(win, op, d.paths, Some(d.folder), true);
            }
        }
    }

    /// Ctrl+V with no files on the clipboard: what a mail program or Remote Desktop has there,
    /// a picture or text becomes files. What to say if there is nothing.
    pub(crate) fn paste_other(&mut self, win: Win) {
        let dest = self.model.cwd.clone();
        let tx = self.sent.0.clone();
        let nowhere = dragdrop::can_unpack();
        self.model.note = Some(("Pasting…".into(), false));
        // Whoever has it may take its time.
        let spawned = std::thread::Builder::new()
            .name("files-paste".into())
            .spawn(move || {
                let _com = crow_win32::com::init_ole().ok();
                let made = match nowhere {
                    true => unpacked(),
                    false => pasted(win, &dest),
                };
                let _ = tx.send((files::FileOp::Move.into(), made, dest));
                win.post(crate::SEND, 0, 0);
            });
        if let Err(e) = spawned {
            eprintln!("not pasted: {e}");
        }
        win.invalidate();
    }
}

fn unpacked() -> Vec<PathBuf> {
    let got = archive::place_to_look()
        .ok()
        .and_then(|dir| dragdrop::unpack(&dir).ok());
    got.unwrap_or_default()
}

/// A picture or text on the clipboard as a file of ours.
fn pasted(win: Win, dest: &Path) -> Vec<PathBuf> {
    let Some(clip) = clipboard::read(win) else {
        return Vec::new();
    };
    let Ok(dir) = archive::place_to_look() else {
        return Vec::new();
    };
    match write_clip(&dir, &clip, dest) {
        Ok(p) => vec![p],
        Err(e) => {
            eprintln!("not pasted: {e}");
            Vec::new()
        }
    }
}

/// Writes what was on the clipboard into a folder, with a name that is free in another one.
fn write_clip(dir: &Path, clip: &clipboard::Clip, dest: &Path) -> Result<PathBuf, String> {
    let named = |stem: &str, ext: &str| {
        let free = fileops::unique(dest, stem, ext);
        dir.join(fileops::file_name(&free))
    };
    match clip {
        clipboard::Clip::Text(t) if t.trim().is_empty() => Err("nothing but spaces".into()),
        clipboard::Clip::Text(t) => {
            let p = named("Pasted text", "txt");
            std::fs::write(&p, t).map_err(|e| e.to_string())?;
            Ok(p)
        }
        clipboard::Clip::Dib(d) => {
            let p = named("Pasted picture", "png");
            let r = crow_render::Renderer::new().map_err(|e| e.message())?;
            let px = r.decode_dib(d).map_err(|e| e.message())?;
            r.save_picture(&p, &px).map_err(|e| e.message())?;
            Ok(p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_on_the_clipboard_becomes_a_file() {
        let d = std::env::temp_dir().join(format!("crow-clip-{}", std::process::id()));
        let dest = d.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let text = |t: &str| clipboard::Clip::Text(t.into());
        let p = write_clip(&d, &text("hello"), &dest).unwrap();
        assert_eq!(fileops::file_name(&p), "Pasted text.txt");
        assert_eq!(std::fs::read_to_string(p).unwrap(), "hello");
        std::fs::write(dest.join("Pasted text.txt"), "").unwrap();
        let p = write_clip(&d, &text("hello"), &dest).unwrap();
        assert_eq!(fileops::file_name(&p), "Pasted text (2).txt");
        // What a cut leaves behind.
        assert!(write_clip(&d, &text(""), &dest).is_err());
        let picture = crow_win32::capture::to_dib(&crow_win32::shell::Bgra {
            width: 2,
            height: 2,
            data: vec![255; 16],
        });
        let _com = crow_win32::com::init_ole().unwrap();
        let p = write_clip(&d, &clipboard::Clip::Dib(picture), &dest).unwrap();
        assert!(std::fs::read(p).unwrap().starts_with(b"\x89PNG"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn what_is_held_over_a_folder_opens_it_and_edges_scroll() {
        const SIZE: (f32, f32) = (1120.0, 700.0);
        let mut m = Model::empty().unwrap();
        m.options = Default::default();
        m.mode = crate::ViewMode::Details;
        m.cwd = "Z:\\x".into();
        *m.entries = (0..60)
            .map(|i| crate::Entry {
                name: format!("{i:02}"),
                path: format!("Z:\\x\\{i:02}").into(),
                is_dir: i < 2,
                ..Default::default()
            })
            .collect();
        m.refresh_view();
        let t = m.table(SIZE);
        let at = |k: usize| (t.x + 40.0, t.y + 32.0 * k as f32 + 16.0);
        let springs = |m: &Model, k: usize| m.springs(SIZE, at(k).0, at(k).1);
        assert_eq!(springs(&m, 1), Some(Held::Folder("Z:\\x\\01".into())));
        assert_eq!(springs(&m, 3), None);
        // That is what is dragged.
        m.select_only(1);
        assert_eq!(springs(&m, 1), None);
        assert!(!m.scroll_at(SIZE, t.x + 40.0, t.y + 5.0));
        assert!(m.scroll_at(SIZE, t.x + 40.0, t.bottom() - 5.0));
        assert!(m.scroll > 0.0);
        assert!(!m.scroll_at(SIZE, t.x + 40.0, t.y + t.h / 2.0));
    }
}
