//! Coming back to the window: what it shows may have changed meanwhile. Where the folder's
//! watcher says so when it does, nothing is read. Elsewhere (a watcher that had to give up,
//! several folders shown as one) it is read on a thread: a list of 100,000 files takes a tenth
//! of a second, a drive that sleeps takes seconds to wake, and a server that is off takes
//! longer to say so.

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;

use crow_win32::{Win, files};

use crate::listing::{self, Entry};
use crate::{App, FOLDER_CHANGED, FRESH, Model, groups, is_virtual};

/// A folder that was read on a thread.
pub struct Fresh {
    entries: std::io::Result<Vec<Entry>>,
    watch: Option<files::Watch>,
}

/// The free space of a drive: for which folder, as its list was when it was asked.
pub struct Space {
    folder: PathBuf,
    list: u64,
    /// (free, total)
    bytes: Option<(u64, u64)>,
}

impl App {
    /// Whether anything that changes in the folder shown is heard of.
    pub(crate) fn hears(&self) -> bool {
        let on = self.watch.as_ref().is_some_and(files::Watch::is_on);
        on && !self.model.desktop && self.watching == self.model.cwd
    }

    /// The window is in front again; `hidden` whether hidden items are to be shown now.
    pub(crate) fn come_to_front(&mut self, win: Win, hidden: bool) {
        let other = std::mem::replace(&mut self.model.show_hidden, hidden) != hidden;
        if !other && self.hears() {
            return;
        }
        let group = groups::name_of(&self.model.cwd).is_some();
        if self.model.desktop || is_virtual(&self.model.cwd) && !group {
            self.model.reload();
        } else if self.model.deep.is_none() {
            self.read_aside(win);
        }
    }

    /// Reads the folder shown on a thread, and has it watched again.
    fn read_aside(&mut self, win: Win) {
        let (dir, hidden) = (self.model.cwd.clone(), self.model.show_hidden);
        let at_it = |f: &(PathBuf, bool, _)| f.0 == dir && f.1 == hidden;
        if self.fresh.as_ref().is_some_and(at_it) {
            return;
        }
        let (tx, rx) = channel();
        let d = dir.clone();
        let spawned = std::thread::Builder::new()
            .name("files-fresh".into())
            .spawn(move || {
                if tx.send(read(&d, hidden, win)).is_ok() {
                    win.post(FRESH, 0, 0);
                }
            });
        match spawned {
            Ok(_) => self.fresh = Some((dir, hidden, rx)),
            Err(e) => eprintln!("the folder isn't read again: {e}"),
        }
    }

    /// It was read.
    pub(crate) fn hear_fresh(&mut self) {
        let read = self.fresh.as_ref().and_then(|f| f.2.try_recv().ok());
        let Some(f) = read else { return };
        let dir = self.fresh.take().map(|f| f.0);
        if dir.as_ref() != Some(&self.model.cwd) || self.model.deep.is_some() {
            return; // one is elsewhere by now
        }
        if let Some(w) = f.watch {
            self.watch = Some(w);
            self.watching = self.model.cwd.clone();
        }
        self.model.relist(f.entries);
    }
}

fn read(dir: &Path, hidden: bool, win: Win) -> Fresh {
    if let Some(name) = groups::name_of(dir) {
        return Fresh {
            entries: Model::read_group(name, hidden),
            watch: None,
        };
    }
    // Before it is read: what changes after that is heard of.
    let watch = files::Watch::start(dir, win, FOLDER_CHANGED).ok();
    Fresh {
        entries: listing::read(dir, hidden),
        watch,
    }
}

impl Model {
    /// How much room the drive of the folder shown has: free, and in all. Each frame says it,
    /// so drives that may keep one waiting are asked only when the list has changed.
    pub(crate) fn free_space(&self) -> Option<(u64, u64)> {
        let path = self.cwd.to_string_lossy();
        if files::is_on_fixed_drive(&path) {
            return files::free_space(&path);
        }
        let list = self.entries.stamp();
        let mut known = self.space.borrow_mut();
        match &*known {
            Some(s) if s.list == list && s.folder == self.cwd => s.bytes,
            _ => {
                let bytes = files::free_space(&path);
                *known = Some(Space {
                    folder: self.cwd.clone(),
                    list,
                    bytes,
                });
                bytes
            }
        }
    }
}
