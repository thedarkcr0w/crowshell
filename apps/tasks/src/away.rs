//! What may keep whoever asks waiting: files on other PCs' drives, and programs being started.
//! Asked on threads of their own, so that the window goes on when a drive doesn't answer.

use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::{Win, files};

/// Whether looking at a file may take long.
pub fn slow(path: &str) -> bool {
    !files::is_on_fixed_drive(path)
}

/// Answers that come when they come.
pub struct Away<T> {
    tx: Sender<T>,
    rx: Receiver<T>,
}

impl<T: Send + 'static> Away<T> {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx }
    }

    /// Has `f` answer; `notify` is told with a message.
    pub fn ask(&self, notify: Option<(Win, u32)>, f: impl FnOnce() -> T + Send + 'static) {
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new()
            .name("tasks-away".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                if tx.send(f()).is_ok()
                    && let Some((win, message)) = notify
                {
                    win.post(message, 0, 0);
                }
            });
    }

    /// What was answered since the last time.
    pub fn take(&self) -> Vec<T> {
        self.rx.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_drives_are_slow() {
        for p in [r"\\server\share\a.exe", r"?:\a.exe", "a.exe", ""] {
            assert!(slow(p), "{p}");
        }
        assert!(!slow(&crow_win32::elevated::system32("cmd.exe")));
    }

    #[test]
    fn answers_come() {
        let a = Away::new();
        a.ask(None, || 7);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut got = Vec::new();
        while got.is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(1));
            got = a.take();
        }
        assert_eq!(got, [7]);
    }
}
