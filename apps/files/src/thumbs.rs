//! Thumbnails on a worker thread: the shell can take a while to make one (first time for a
//! photo or video), so the window asks here and gets results back by a posted message.

use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::shell::Bgra;
use crow_win32::{Win, files};

pub struct Thumbs {
    /// (key, path, size in pixels)
    requests: Sender<(String, String, u32)>,
    /// (key, thumbnail)
    results: Receiver<(String, Option<Bgra>)>,
}

impl Thumbs {
    /// Starts the worker; `msg` is posted to `win` after each finished thumbnail.
    pub fn start(win: Win, msg: u32) -> Self {
        let (requests, req_rx) = channel::<(String, String, u32)>();
        let (res_tx, results) = channel();
        let spawned = std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                for (key, path, px) in req_rx {
                    let t = files::thumbnail(&path, px);
                    if res_tx.send((key, t)).is_err() {
                        break;
                    }
                    win.post(msg, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("thumbnail worker not started: {e}");
        }
        Self { requests, results }
    }

    /// A grid thumbnail; the result comes back under the path.
    pub fn request(&self, path: String, px: u32) {
        let _ = self.requests.send((path.clone(), path, px));
    }

    /// A thumbnail returned under `key` (the preview pane's, at another size).
    pub fn request_keyed(&self, key: String, path: String, px: u32) {
        let _ = self.requests.send((key, path, px));
    }

    /// Finished thumbnails since the last call.
    pub fn take(&self) -> Vec<(String, Option<Bgra>)> {
        self.results.try_iter().collect()
    }
}
