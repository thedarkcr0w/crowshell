//! Thumbnails on a worker thread: the shell can take a while to make one (first time for a
//! photo or video), so the window asks here and gets results back by a posted message.

use std::sync::mpsc::{Receiver, channel};

use crow_win32::shell::Bgra;
use crow_win32::{Win, files};

use crate::worker::Worker;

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
            let path: String = path;
            let t = match icon {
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

    /// A thumbnail returned under `key` (the preview pane's, at another size).
    pub fn request_keyed(&self, key: String, path: String, px: u32) {
        self.requests.push((key, path, px, false));
    }

    /// Finished thumbnails since the last call.
    pub fn take(&self) -> Vec<(String, Option<Bgra>)> {
        self.results.try_iter().collect()
    }
}
