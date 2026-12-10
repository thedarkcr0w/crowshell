//! Thumbnails on a worker thread: the shell can take a while to make one (first time for a
//! photo or video), so the window asks here and gets results back by a posted message.

use std::sync::mpsc::{Receiver, channel};

use crow_win32::shell::Bgra;
use crow_win32::{Win, files};

use crate::worker::Worker;

/// Before the key of an icon.
pub const ICON: &str = "icon:";

pub struct Thumbs {
    /// (key, path, size in pixels, whether only its icon is wanted)
    requests: Worker<(String, String, u32, bool)>,
    /// (key, thumbnail)
    results: Receiver<(String, Option<Bgra>)>,
}

impl Thumbs {
    /// `msg` is posted to `win` after each finished thumbnail.
    pub fn start(win: Win, msg: u32) -> Self {
        let (res_tx, results) = channel();
        let requests = Worker::new("thumbnails", move |(key, path, px, icon)| {
            let (key, path): (String, String) = (key, path);
            let t = match icon || key.starts_with(ICON) {
                true => files::icon(&path, px),
                false => files::thumbnail(&path, px),
            };
            if res_tx.send((key, t)).is_ok() {
                win.post(msg, 0, 0);
            }
        });
        Self { requests, results }
    }

    /// A grid thumbnail; the result comes back under the path.
    pub fn request(&self, path: String, px: u32, icon: bool) {
        self.requests.push((path.clone(), path, px, icon));
    }

    /// Grid thumbnails of what is seen now, before any that were asked for earlier: those may
    /// have been scrolled past.
    pub fn request_first(&self, paths: Vec<String>, px: u32, icon: bool) {
        for p in paths.into_iter().rev() {
            self.requests.push_first((p.clone(), p, px, icon));
        }
    }

    /// The icon of a file in the list; the result's key begins with [`ICON`].
    pub fn request_icon(&self, key: String, path: String, px: u32) {
        self.requests.push((format!("{ICON}{key}"), path, px, true));
    }

    /// A thumbnail returned under `key` (the preview pane's, at another size).
    pub fn request_keyed(&self, key: String, path: String, px: u32) {
        self.requests.push((key, path, px, false));
    }

    /// Finished thumbnails since the last call.
    pub fn take(&self) -> Vec<(String, Option<Bgra>)> {
        self.results.try_iter().collect()
    }
}
