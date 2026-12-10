//! What the user asked for and is not done yet ([`Doing`]), for windows that work on threads of
//! their own. One that is closed meanwhile ([`Closing`]) is only hidden, and goes when all of
//! it is done; what went wrong then is told by the next one ([`left_word`]).

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use crow_win32::Win;

/// The page each thing was asked for on.
static ALL: Mutex<Vec<usize>> = Mutex::new(Vec::new());
thread_local! {
    /// The page that is seen to now, on the window's thread.
    static PAGE: Cell<usize> = const { Cell::new(0) };
}

fn all() -> MutexGuard<'static, Vec<usize>> {
    ALL.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Something the user asked for, until this is dropped.
pub struct Doing(usize);

impl Doing {
    /// For the page that is seen to now ([`at`]).
    pub fn begin() -> Self {
        let page = PAGE.get();
        all().push(page);
        Self(page)
    }
}

impl Drop for Doing {
    fn drop(&mut self) {
        let mut v = all();
        if let Some(i) = v.iter().position(|p| *p == self.0) {
            v.swap_remove(i);
        }
    }
}

/// What begins from now on is for this page.
pub fn at(page: usize) {
    PAGE.set(page);
}

/// Whether something is not done yet.
pub fn any() -> bool {
    !all().is_empty()
}

/// Whether something of a page's is not done yet.
pub fn on(page: usize) -> bool {
    all().contains(&page)
}

/// How a window closes.
pub struct Closing {
    app: &'static str,
    hidden: bool,
}

impl Closing {
    /// `app`: the name of the file for what the next window says.
    pub fn new(app: &'static str) -> Self {
        Self { app, hidden: false }
    }

    /// `WM_CLOSE`: whether it was hidden instead, as something is not done yet.
    pub fn close(&mut self, win: Win) -> bool {
        self.hidden = any();
        if self.hidden {
            win.hide();
        }
        self.hidden
    }

    /// It was closed, and only isn't gone yet.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Something went wrong that nobody sees now.
    pub fn wrong(&self, text: &str) {
        if let Some(p) = file(self.app) {
            let before = std::fs::read_to_string(&p).unwrap_or_default();
            let _ = std::fs::write(p, joined(&before, text));
        }
    }

    /// After what the workers sent was seen to: goes when nothing is left to do.
    pub fn settle(&self, win: Win) {
        if self.hidden && !any() {
            win.close();
        }
    }

    /// The user opened it again: shows it, with what it has to say.
    pub fn again(&mut self, win: Win) -> Option<String> {
        if !std::mem::take(&mut self.hidden) {
            return None;
        }
        win.show_and_activate();
        left_word(self.app)
    }
}

/// What went wrong after the last window of this app was closed; told once.
pub fn left_word(app: &str) -> Option<String> {
    let p = file(app)?;
    let text = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(p);
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

fn file(app: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join(format!("{app}-wrong")))
}

/// One line for all of it, as it is shown.
fn joined(before: &str, text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match before.trim() {
        "" => text,
        b if b.split(" \u{B7} ").any(|t| t == text) => b.into(),
        b => format!("{b} \u{B7} {text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_asked_for_is_known_by_its_page() {
        at(901);
        let (a, b) = (Doing::begin(), Doing::begin());
        at(902);
        let c = Doing::begin();
        drop(a);
        assert!(any() && on(901) && on(902) && !on(903));
        drop(b);
        assert!(!on(901));

        // A window (never shown) that is closed now is still there until `c` is done.
        use crow_win32::msg::{self, Msg, WM_APP, WM_CLOSE, WM_DESTROY};
        use crow_win32::{Window, WindowClass, WindowHandler, WindowOptions};
        struct Gone(std::rc::Rc<std::cell::Cell<bool>>, Closing);
        impl WindowHandler for Gone {
            fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
                match m.id {
                    WM_CLOSE => self.1.close(win).then_some(0),
                    WM_APP => {
                        self.1.settle(win);
                        Some(0)
                    }
                    WM_DESTROY => {
                        self.0.set(!any());
                        msg::post_quit(0);
                        Some(0)
                    }
                    _ => None,
                }
            }
        }
        let class = WindowClass::register("CrowShell.Test.Doing").unwrap();
        let opts = WindowOptions {
            title: "Doing".into(),
            kind: crow_win32::WindowKind::LayeredPopup,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let good = std::rc::Rc::new(std::cell::Cell::new(false));
        let handler = Gone(good.clone(), Closing::new("test"));
        let window = Window::create(&class, &opts, Box::new(handler)).unwrap();
        let h = window.win().hwnd();
        h.post(WM_CLOSE, 0, 0);
        h.post(WM_APP, 0, 0); // something else is done
        let done = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let there = h.is_window();
            drop(c);
            h.post(WM_APP, 0, 0);
            there
        });
        msg::run_message_loop();
        assert!(done.join().unwrap(), "gone before it was done");
        assert!(good.get() && !on(902));
    }

    #[test]
    fn says_everything_once() {
        let a = joined("", "Disks: It\nfailed");
        assert_eq!(a, "Disks: It failed");
        assert_eq!(joined(&a, "Disks: It failed"), a);
        assert_eq!(joined(&a, "No"), "Disks: It failed \u{B7} No");
    }
}
