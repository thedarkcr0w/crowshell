//! Tests that do with a window what hands do: it gets the messages of the mouse and the
//! keyboard, and is never shown.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;

use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, dpi};

use crow_win32::files;

use crate::{App, Model, ViewMode};

/// Posted: the next step.
const NEXT: u32 = WM_APP + 900;

type Check = Box<dyn FnOnce(&mut App, Win)>;

/// What the hands do next. Each one is done after everything before it was handled, so that
/// a check may post messages of its own: they come before the step after it.
enum Step {
    Post(u32, usize, isize),
    /// A key is held from now on, or let go.
    Hold(u16, bool),
    Look(Check),
    /// Until something is so: the window goes on meanwhile, timers too. (When it began.)
    Wait(Box<dyn Fn(&mut App) -> bool>, Option<std::time::Instant>),
}

/// The timer of a step that waits.
const WAIT: usize = 0x7E57;

type Steps = Rc<RefCell<VecDeque<Step>>>;

/// The window, which lets the test look into it between two messages.
struct Probe {
    app: App,
    steps: Steps,
}

impl WindowHandler for Probe {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id == WM_TIMER && m.wparam == WAIT {
            win.kill_timer(WAIT);
            win.post(NEXT, 0, 0);
            return Some(0);
        }
        if m.id != NEXT {
            return self.app.on_message(win, m);
        }
        // What Windows makes of a key comes after it.
        if m.wparam > 0 {
            win.post(NEXT, m.wparam - 1, 0);
            return Some(0);
        }
        let step = self.steps.borrow_mut().pop_front();
        match step {
            Some(Step::Post(id @ (WM_KEYDOWN | WM_SYSKEYDOWN), w, l)) => {
                win.post(id, w, l);
                win.post(NEXT, 1, 0);
                return Some(0);
            }
            Some(Step::Post(id, w, l)) => win.post(id, w, l),
            Some(Step::Hold(vk, down)) => msg::pretend_key(vk, down),
            Some(Step::Look(check)) => check(&mut self.app, win),
            Some(Step::Wait(done, began)) => {
                if !done(&mut self.app) {
                    let began = began.unwrap_or_else(std::time::Instant::now);
                    assert!(began.elapsed().as_secs() < 20, "it never was");
                    self.steps
                        .borrow_mut()
                        .push_front(Step::Wait(done, Some(began)));
                    win.set_timer(WAIT, 20);
                    return Some(0);
                }
            }
            None => return Some(0),
        }
        win.post(NEXT, 0, 0);
        Some(0)
    }
}

struct Hands {
    window: Window,
    _class: WindowClass,
    steps: Steps,
    dir: PathBuf,
}

impl Hands {
    /// A window on a new folder with folders ("a/") and files in it.
    fn new(name: &str, items: &[&str]) -> Self {
        let dir = std::env::temp_dir().join(format!("crow-hands-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in items {
            match i.strip_suffix('/') {
                Some(d) => std::fs::create_dir_all(dir.join(d)).unwrap(),
                None => std::fs::write(dir.join(i), "x").unwrap(),
            }
        }
        let mut model = Model::new(dir.clone()).unwrap();
        model.options = Default::default();
        model.mode = ViewMode::Details;
        model.refresh_view();
        let class = WindowClass::register_with(&format!("CrowShell.Hands.{name}"), true).unwrap();
        let opts = WindowOptions {
            title: "Files test".into(),
            kind: Default::default(),
            width_dips: 1000.0,
            height_dips: 700.0,
            no_redirection_bitmap: false,
        };
        let steps: Steps = Default::default();
        let probe = Probe {
            app: App::new(model, None),
            steps: steps.clone(),
        };
        let window = Window::create(&class, &opts, Box::new(probe)).unwrap();
        Self {
            window,
            _class: class,
            steps,
            dir,
        }
    }

    fn win(&self) -> Win {
        self.window.win()
    }

    fn step(&self, s: Step) {
        self.steps.borrow_mut().push_back(s);
    }

    fn post(&self, id: u32, wparam: usize, (x, y): (f32, f32)) {
        let d = self.win().dpi();
        let (x, y) = (dpi::to_px(x, d) as isize, dpi::to_px(y, d) as isize);
        self.step(Step::Post(id, wparam, y << 16 | x & 0xFFFF));
    }

    fn click(&self, at: (f32, f32)) {
        self.post(WM_LBUTTONDOWN, 1, at);
        self.post(WM_LBUTTONUP, 0, at);
    }

    fn double_click(&self, at: (f32, f32)) {
        self.click(at);
        self.post(WM_LBUTTONDBLCLK, 1, at);
        self.post(WM_LBUTTONUP, 0, at);
    }

    fn key(&self, vk: u16) {
        self.step(Step::Post(WM_KEYDOWN, vk as usize, 0));
    }

    /// A key with another held: Ctrl, Shift.
    fn with(&self, held: u16, vk: u16) {
        self.step(Step::Hold(held, true));
        self.key(vk);
        self.step(Step::Hold(held, false));
    }

    /// A key with Alt, which Windows sends as a system key.
    fn alt(&self, vk: u16) {
        self.step(Step::Hold(VK_MENU.0, true));
        self.step(Step::Post(WM_SYSKEYDOWN, vk as usize, 1 << 29));
        self.step(Step::Hold(VK_MENU.0, false));
    }

    /// The mouse's side buttons: 1 back, 2 forward.
    fn side_button(&self, which: usize) {
        self.step(Step::Post(WM_XBUTTONUP, which << 16, 0));
    }

    fn text(&self, s: &str) {
        let mut units = [0u16; 2];
        for c in s.chars() {
            for u in c.encode_utf16(&mut units) {
                self.step(Step::Post(WM_CHAR, *u as usize, 0));
            }
        }
    }

    fn look(&self, f: impl FnOnce(&mut App, Win) + 'static) {
        self.step(Step::Look(Box::new(f)));
    }

    /// Waits until something is so, while the window goes on.
    fn until(&self, f: impl Fn(&mut App) -> bool + 'static) {
        self.step(Step::Wait(Box::new(f), None));
    }

    /// Everything that was asked for happens; the window closes.
    fn end(self) {
        self.step(Step::Post(WM_CLOSE, 0, 0));
        self.win().post(NEXT, 0, 0);
        msg::run_message_loop();
        assert!(self.steps.borrow().is_empty(), "all was done");
        drop(self.window);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Where row `k` is, on the name of what is in it.
fn row(k: usize) -> (f32, f32) {
    let y = crate::COLS_Y + crate::COLS_H + 32.0 * k as f32 + 16.0;
    (crate::SIDEBAR_W + crate::M + 45.0, y)
}

fn chosen(app: &App) -> Vec<String> {
    let all = app.model.selection();
    all.iter().map(|p| crate::fileops::file_name(p)).collect()
}

#[test]
fn into_a_folder_and_back() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("back", &["a/", "b/", "c.txt"]);
    h.click(row(1));
    h.look(|app, _| assert_eq!(chosen(app), ["b"]));
    std::fs::write(h.dir.join("b").join("x.txt"), "").unwrap();
    std::fs::write(h.dir.join("b").join("y.txt"), "").unwrap();
    h.double_click(row(1));
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, dir.join("b"));
        // What is under the mouse now wasn't clicked.
        assert!(chosen(app).is_empty(), "{:?}", chosen(app));
    });
    h.key(VK_BACK.0);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, dir);
        assert_eq!(chosen(app), ["b"]);
    });
    // Forward and back again with the mouse.
    h.side_button(1);
    h.look(|app, _| assert!(app.model.cwd.ends_with("b")));
    h.click(row(0));
    h.side_button(1);
    h.look(|app, _| assert_eq!(chosen(app), ["b"]));
    h.side_button(2);
    h.look(|app, _| assert_eq!(chosen(app), ["x.txt"]));
    h.end();
}

#[test]
fn backspace_goes_up_or_back() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("backspace", &["a/", "b/", "b/x/"]);
    let dir = h.dir.clone();
    h.double_click(row(1));
    h.double_click(row(0));
    // Alt+Up, then Backspace: back to where Alt+Up came from.
    h.alt(VK_UP.0);
    let b = dir.join("b");
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, b);
        app.model.options.back_key = true;
    });
    h.key(VK_BACK.0);
    let x = dir.join("b").join("x");
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, x);
        app.model.options.back_key = false;
    });
    // As in XP: up.
    h.key(VK_BACK.0);
    let b = dir.join("b");
    h.look(move |app, _| assert_eq!(app.model.cwd, b));
    h.end();
}

#[test]
fn alt_and_a_double_click_is_properties() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("alt", &["a/", "b.txt"]);
    let dir = h.dir.clone();
    // (Alt can't be held down for a posted message: what it does is asked for at once.)
    h.look(move |app, win| {
        app.alt_double_click(win, 1);
        assert_eq!(app.asked_properties, [dir.join("b.txt")]);
        assert_eq!(chosen(app), ["b.txt"]);
        assert_eq!(app.model.cwd, dir, "nothing was opened");
    });
    h.end();
}

#[test]
fn what_was_typed_comes_again() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("typed", &["a/", "b/"]);
    let (a, b) = (h.dir.join("a"), h.dir.join("b"));
    let typed: Vec<String> = [&a, &b].map(|p| p.to_string_lossy().into()).to_vec();
    h.look(move |app, _| app.model.typed.list = typed);
    // F4, then Down twice and Up: the first one; Enter goes there.
    h.key(0x73);
    h.key(VK_DOWN.0);
    h.key(VK_DOWN.0);
    let shown = b.to_string_lossy().into_owned();
    h.look(move |app, _| {
        assert_eq!(app.model.path_edit.as_ref().unwrap().text, shown);
        assert_eq!(app.model.typed.at, Some(1));
    });
    h.key(VK_UP.0);
    h.key(VK_RETURN.0);
    let to = a.clone();
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, to);
        assert!(app.model.path_edit.is_none());
    });
    // Esc puts back what was there, a second one ends editing.
    h.key(0x73);
    h.key(VK_DOWN.0);
    h.key(VK_ESCAPE.0);
    let here = a.to_string_lossy().into_owned();
    h.look(move |app, _| {
        assert_eq!(app.model.path_edit.as_ref().unwrap().text, here);
        assert_eq!(app.model.typed.at, None);
    });
    h.key(VK_ESCAPE.0);
    h.look(|app, _| assert!(app.model.path_edit.is_none()));
    // A click on the second line of the list goes there. (Given at once: what the check
    // posted would come after the next check.)
    h.key(0x73);
    h.key(VK_DOWN.0);
    let to = b.clone();
    h.look(move |app, win| {
        let r = app
            .model
            .typed_list(App::size(win))
            .expect("the list is open");
        let at = (r.x + 30.0, r.y + 4.0 + 1.5 * crate::typed::ROW_H);
        let d = win.dpi();
        let (x, y) = (dpi::to_px(at.0, d) as isize, dpi::to_px(at.1, d) as isize);
        for (id, wparam) in [(WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)] {
            let lparam = y << 16 | x & 0xFFFF;
            app.on_message(win, crow_win32::Msg { id, wparam, lparam });
        }
        assert_eq!(app.model.cwd, to);
    });
    h.end();
}

/// Enter on a share that never answers: the window goes on at once (Windows would say
/// nothing for 20 s), and where it leads is found out on a thread.
#[test]
fn a_share_that_is_gone_is_looked_for_on_a_thread() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("far", &["a/"]);
    let here = h.dir.clone();
    // An address that is never anyone's (RFC 5737), another each time: Windows remembers
    // for a while that a server did not answer.
    let n = std::process::id() % 200 + 20;
    let far = format!(r"\\192.0.2.{n}\x\y");
    let began = Rc::new(RefCell::new(None));
    let b = began.clone();
    h.look(move |app, _| {
        app.model.path_edit = Some(crate::pathbar::PathEdit::new(far));
        *b.borrow_mut() = Some(std::time::Instant::now());
    });
    h.key(VK_RETURN.0);
    h.look(move |app, _| {
        let took = began.borrow().unwrap().elapsed();
        assert!(took.as_millis() < 1500, "the window waited {took:?}");
        assert!(app.going.is_some());
        assert_eq!(app.model.cwd, here);
        // What it finds in 20 s is not waited for.
        app.going = None;
    });
    h.end();
}

/// Where a typed path on a share leads comes late (20 s for one that is gone); the user went
/// into another folder meanwhile: the late answer takes nobody anywhere, as in Explorer, where
/// going elsewhere ends what was asked before. Where nobody went elsewhere, it is followed.
#[test]
fn a_late_answer_of_the_path_bar_is_not_followed_after_going_elsewhere() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("late", &["a/", "b/"]);
    let (tx, rx) = std::sync::mpsc::channel();
    let (b, here) = (h.dir.join("b"), h.dir.clone());
    h.look(move |app, _| {
        // As Enter on a far path leaves it: asked on a thread, from here.
        app.going = Some(rx);
        app.model.note = Some(("Looking for it…".into(), false));
    });
    h.double_click(row(0));
    let a = h.dir.join("a");
    let to = Some(crate::goto::To::Folder(b.clone()));
    h.look(move |app, win| {
        assert_eq!(app.model.cwd, a);
        tx.send(("\\\\far\\b".to_string(), here, to)).unwrap();
        win.post(crate::GOTO_READY, 0, 0);
    });
    let a = h.dir.join("a");
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, a, "taken elsewhere by what was typed before");
        assert!(app.going.is_none());
    });
    // Asked from where the window still is: it goes there.
    let (tx, rx) = std::sync::mpsc::channel();
    let a = h.dir.join("a");
    h.look(move |app, win| {
        app.going = Some(rx);
        tx.send((
            "\\\\far\\b".to_string(),
            a,
            Some(crate::goto::To::Folder(b)),
        ))
        .unwrap();
        win.post(crate::GOTO_READY, 0, 0);
    });
    let b = h.dir.join("b");
    h.look(move |app, _| assert_eq!(app.model.cwd, b));
    h.end();
}

/// A folder read on a thread (a share, a stick; here the same folder by its long name, which
/// is not on a drive letter): what was renamed or made in it is selected once it is read
/// again, as where it is read at once, so that the box to name the new folder in is seen.
#[test]
fn what_is_renamed_or_made_far_away_is_selected() {
    let _com = crow_win32::com::init_ole().unwrap();
    crate::places::THREADS.with(|t| t.set(true));
    let h = Hands::new("farsel", &["a.txt", "b.txt"]);
    let far = PathBuf::from(format!(r"\\?\{}", h.dir.display()));
    h.look(move |app, win| {
        assert!(app.model.reads_far(&far));
        app.model.open_dir(far, false);
        // (Painting reads what is wanted; this window is never painted.)
        app.read_place(win);
    });
    h.until(|app| !app.model.place.is_new() && app.model.view.len() == 2);
    h.click(row(0));
    h.key(0x71); // F2
    h.text("c");
    h.key(VK_RETURN.0);
    h.look(|app, win| app.read_place(win));
    h.until(|app| app.model.entries.iter().any(|e| e.name == "c.txt"));
    h.look(|app, _| assert_eq!(chosen(app), ["c.txt"]));
    // Ctrl+Shift+N: the new folder is selected, its name being typed.
    h.step(Step::Hold(VK_CONTROL.0, true));
    h.step(Step::Hold(VK_SHIFT.0, true));
    h.key(b'N' as u16);
    h.step(Step::Hold(VK_SHIFT.0, false));
    h.step(Step::Hold(VK_CONTROL.0, false));
    h.look(|app, win| app.read_place(win));
    h.until(|app| app.model.entries.len() == 3);
    h.look(|app, _| {
        assert_eq!(chosen(app), ["New folder"]);
        assert!(app.model.rename.is_some());
    });
    h.key(VK_ESCAPE.0);
    h.end();
}

#[test]
fn a_box_with_the_mouse() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("box", &["a.txt", "b.txt", "c.txt", "d.txt"]);
    // From below the list up over the last two.
    let below = (row(0).0 + 200.0, row(6).1);
    h.post(WM_LBUTTONDOWN, 1, below);
    h.post(WM_MOUSEMOVE, 1, (below.0 - 50.0, row(2).1));
    h.look(|app, _| {
        assert!(app.model.band.is_some());
        assert_eq!(chosen(app), ["c.txt", "d.txt"]);
    });
    h.post(WM_LBUTTONUP, 0, (below.0 - 50.0, row(2).1));
    h.look(|app, _| {
        assert!(app.model.band.is_none());
        assert_eq!(chosen(app), ["c.txt", "d.txt"]);
    });
    // A click beside them: nothing is selected.
    h.click(below);
    h.look(|app, _| assert!(chosen(app).is_empty()));
    // From beside a name, where dates are.
    let beside = (row(0).0 + 420.0, row(0).1);
    h.post(WM_LBUTTONDOWN, 1, beside);
    h.post(WM_MOUSEMOVE, 1, (beside.0 - 10.0, row(1).1));
    h.post(WM_LBUTTONUP, 0, (beside.0 - 10.0, row(1).1));
    h.look(|app, _| {
        assert_eq!(chosen(app), ["a.txt", "b.txt"]);
        assert!(!app.dragging);
    });
    h.end();
}

#[test]
fn names_are_changed_one_after_the_other() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("names", &["a.txt", "b.txt", "c.txt"]);
    h.click(row(0));
    h.key(0x71);
    h.look(|app, _| {
        let r = app.model.rename.as_ref().unwrap();
        // Without its extension.
        assert_eq!((r.edit.text.as_str(), r.edit.selection()), ("a.txt", 0..1));
    });
    // What no name has isn't typed, a dot drops no extension.
    h.text("a?1.2");
    h.key(VK_TAB.0);
    h.look(|app, _| {
        let r = app.model.rename.as_ref().unwrap();
        assert_eq!(r.path.file_name().unwrap(), "b.txt");
    });
    // A name that is taken can be put right.
    h.text("c");
    h.key(VK_RETURN.0);
    h.look(|app, _| {
        let r = app.model.rename.as_ref().unwrap();
        assert_eq!(r.edit.text, "c.txt");
        assert!(app.model.note.as_ref().unwrap().1);
    });
    h.key(VK_ESCAPE.0);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        assert!(app.model.rename.is_none());
        assert!(dir.join("a1.2.txt").is_file() && dir.join("b.txt").is_file());
        // All of them.
        app.model.select_all();
        app.start_rename(win);
    });
    h.text("Z");
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        for n in ["Z (1).txt", "Z (2).txt", "Z (3).txt"] {
            assert!(dir.join(n).is_file(), "{n}");
        }
        app.undo(win);
        for n in ["a1.2.txt", "b.txt", "c.txt"] {
            assert!(dir.join(n).is_file(), "{n}");
        }
    });
    h.end();
}

#[test]
fn what_is_typed_in_the_fields() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("fields", &["sub/", "a.txt", "b.png", "c.txt"]);
    h.key(0x72); // F3
    h.text("*.txt");
    h.look(|app, _| {
        assert!(app.model.searching);
        assert_eq!(app.model.view.len(), 2);
    });
    // Nothing happens to files from there, and it doesn't go up.
    h.key(VK_DELETE.0);
    // (What Backspace does comes as the character Windows makes of the key.)
    h.key(VK_BACK.0);
    h.look(|app, _| assert_eq!(app.model.query, "*.tx"));
    h.text("t");
    // Into the list, and what is found stays selected when all is seen again.
    h.key(VK_DOWN.0);
    h.key(VK_DOWN.0);
    h.look(|app, _| {
        assert!(!app.model.searching);
        assert_eq!(chosen(app), ["c.txt"]);
    });
    h.key(VK_ESCAPE.0);
    h.look(|app, _| {
        assert_eq!(app.model.view.len(), 4);
        assert_eq!(chosen(app), ["c.txt"]);
    });
    // Sorted another way: still that one.
    h.look(|app, _| {
        app.model.sort_by(crate::Sort::Size);
        assert_eq!(chosen(app), ["c.txt"]);
    });
    // The path bar: from here, and back.
    h.key(0x73); // F4
    h.text("sub");
    h.key(VK_RETURN.0);
    h.look(|app, _| assert!(app.model.cwd.ends_with("sub"), "{:?}", app.model.cwd));
    h.key(0x73);
    h.text("..");
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert_eq!(app.model.cwd, dir);
        assert!(dir.join("c.txt").is_file());
    });
    h.end();
}

#[test]
fn the_list_is_dragged_by_its_bar() {
    let _com = crow_win32::com::init_ole().unwrap();
    let many: Vec<String> = (0..80).map(|i| format!("a{i:02}.txt")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let h = Hands::new("bar", &many);

    h.look(move |app, win| {
        let (_, thumb) = app.model.scrollbar(App::size(win)).unwrap();

        // Where it is now isn't known when the messages are posted: they are sent from here.
        let post = |id, w, y: f32| {
            let d = win.dpi();
            let (x, y) = (dpi::to_px(thumb.x + 4.0, d), dpi::to_px(y, d));
            win.post(id, w, (y as isize) << 16 | x as isize);
        };
        post(WM_LBUTTONDOWN, 1, thumb.y + 4.0);
        post(WM_MOUSEMOVE, 1, thumb.y + 2000.0);
        post(WM_LBUTTONUP, 0, thumb.y + 2000.0);
    });
    h.look(|app, win| {
        let most = app.model.max_scroll(App::size(win));
        assert!(most > 500.0 && app.model.scroll == most);
        assert!(app.model.bar_held.is_none() && chosen(app).is_empty());
    });
    h.end();
}

#[test]
fn a_new_folder_is_seen() {
    let _com = crow_win32::com::init_ole().unwrap();
    let many: Vec<String> = (0..60).map(|i| format!("a{i:02}/")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let h = Hands::new("new", &many);
    h.look(|app, win| {
        app.navigate(win, Model::new_folder);
        assert!(app.model.into_view && app.model.rename.is_some());
        assert!(app.model.selected.is_some_and(|k| k > 50));
    });
    h.end();
}

#[test]
fn a_folder_is_not_read_again_for_nothing() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("fresh", &["a.txt", "b.txt"]);
    h.look(|app, win| {
        assert!(app.hears());
        let hidden = app.model.show_hidden;
        app.come_to_front(win, hidden);
        assert!(
            app.fresh.is_none(),
            "its watcher says when something changes"
        );
        // Other things are to be shown: not on the window's thread.
        app.come_to_front(win, !hidden);
        assert!(app.fresh.is_some());
        app.come_to_front(win, hidden);
        // Nobody says what changes any more.
        (app.watch, app.fresh) = (None, None);
        std::fs::write(app.model.cwd.join("c.txt"), "").unwrap();
        app.come_to_front(win, hidden);
        assert_eq!(app.model.entries.len(), 2);
        while app.fresh.is_some() {
            app.hear_fresh();
        }
        assert_eq!(app.model.entries.len(), 3);
        assert!(app.hears());
        // Of a folder that was left meanwhile nothing is heard.
        app.watch = None;
        app.come_to_front(win, hidden);
        let here = std::mem::replace(&mut app.model.cwd, "C:\\".into());
        std::fs::write(here.join("d.txt"), "").unwrap();
        while app.fresh.is_some() {
            app.hear_fresh();
        }
        assert_eq!(app.model.entries.len(), 3);
        assert!(app.watch.is_none());
        app.model.cwd = here;
    });
    h.end();
}

#[test]
fn another_ending_takes_enter_twice() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("ending", &["a.txt", "b.txt", "c.x/"]);
    let there = |h: &Hands, name: &str, yes: bool| {
        let p = h.dir.join(name);
        let name = name.to_string();
        h.look(move |_, _| assert_eq!(p.exists(), yes, "{name}"));
    };
    let retype = |h: &Hands, text: &'static str| {
        h.key(0x71);
        h.look(move |app, _| {
            let r = app.model.rename.as_mut().unwrap();
            r.edit.select_all();
            r.edit.insert(text);
        });
    };
    h.click(row(1));
    retype(&h, "a.exe");
    h.key(VK_RETURN.0);
    there(&h, "a.txt", true);
    h.look(|app, _| assert!(app.model.rename.as_ref().unwrap().asking().is_some()));
    h.key(VK_RETURN.0);
    there(&h, "a.exe", true);
    h.look(|app, _| assert!(app.model.rename.is_none()));
    // A click elsewhere asks, too, and does nothing else; the next one is no yes.
    retype(&h, "a.txt");
    h.click(row(2));
    h.look(|app, _| {
        assert!(app.model.rename.as_ref().unwrap().asking().is_some());
        assert_eq!(chosen(app), ["a.exe"]);
    });
    h.click(row(2));
    h.look(|app, _| {
        assert!(app.model.rename.is_none());
        assert_eq!(chosen(app), ["b.txt"]);
    });
    there(&h, "a.exe", true);
    // Folders have no endings.
    h.click(row(0));
    retype(&h, "c.y");
    h.key(VK_RETURN.0);
    there(&h, "c.y", true);
    h.end();
}

#[test]
fn what_is_selected_turns_around() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("invert", &["a.txt", "b.txt", "c.txt", "d.txt"]);
    h.click(row(1));
    h.look(|app, _| {
        app.model.invert_selection();
        assert_eq!(chosen(app), ["a.txt", "c.txt", "d.txt"]);
        app.model.invert_selection();
        assert_eq!(chosen(app), ["b.txt"]);
        app.model.extend_to(3);
    });
    // By the menu of what is beside the files, which lets go of them first.
    let below = (row(0).0 + 200.0, row(6).1);
    h.post(WM_RBUTTONDOWN, 2, below);
    h.post(WM_RBUTTONUP, 0, below);
    h.look(|app, win| {
        assert!(chosen(app).is_empty());
        app.on_menu_pick(win, crate::MI_INVERT);
        assert_eq!(chosen(app), ["a.txt"]);
        app.model.select_all();
        app.model.invert_selection();
        assert!(chosen(app).is_empty() && app.model.selected.is_none());
        app.model.invert_selection();
        assert_eq!(chosen(app).len(), 4);
        app.on_menu_pick(win, crate::MI_SELECT_NONE);
        assert!(chosen(app).is_empty());
    });
    h.end();
}

#[test]
fn a_column_is_dragged_by_its_title() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("columns", &["a.txt", "b.txt"]);
    let y = crate::COLS_Y + 15.0;
    use crate::Sort::{Modified, Name, Size, Type};
    let mut m = Model::empty().unwrap();
    (m.options, m.mode) = (Default::default(), ViewMode::Details);
    m.cwd = h.dir.clone();
    let cols = m.columns(App::size(h.win()));
    let at = |c, right: bool| {
        let r = cols.iter().find(|x| x.0 == c).unwrap().1;
        (if right { r.right() - 10.0 } else { r.x + 30.0 }, y)
    };
    let titles = |app: &App, win| -> Vec<crate::Sort> {
        let all = app.model.columns(App::size(win));
        all.into_iter().map(|c| c.0).collect()
    };
    h.look(move |app, win| assert_eq!(titles(app, win), [Name, Modified, Type, Size]));
    // Past the middle of the next one, and on.
    h.post(WM_LBUTTONDOWN, 1, at(Modified, false));
    h.post(WM_MOUSEMOVE, 1, at(Type, true));
    h.post(WM_MOUSEMOVE, 1, at(Size, true));
    h.post(WM_LBUTTONUP, 0, at(Size, true));
    h.look(move |app, win| {
        assert_eq!(titles(app, win), [Name, Type, Size, Modified]);
        assert_eq!(app.model.sort, Name, "that was no click");
        assert!(app.column.is_none());
    });
    // Far to the left: the name stays first.
    h.post(WM_LBUTTONDOWN, 1, at(Size, false));
    h.post(WM_MOUSEMOVE, 1, (5.0, y));
    h.post(WM_LBUTTONUP, 0, (5.0, y));
    h.look(move |app, win| {
        assert_eq!(titles(app, win), [Name, Modified, Type, Size]);
    });
    // The name itself can't be taken, and a click still sorts.
    h.post(WM_LBUTTONDOWN, 1, (row(0).0, y));
    h.post(WM_MOUSEMOVE, 1, at(Size, true));
    h.look(|app, _| assert!(app.column.is_none()));
    h.post(WM_LBUTTONUP, 0, (row(0).0, y));
    h.click(at(Type, false));
    h.look(move |app, win| {
        assert_eq!(app.model.sort, Type);
        assert_eq!(titles(app, win), [Name, Modified, Type, Size]);
    });
    h.end();
}

#[test]
fn a_new_shortcut_is_named() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("link", &["a.txt", "sub/"]);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        let (to, sub) = (dir.join("a.txt"), dir.join("sub"));
        // One is elsewhere by now: it is only made.
        app.make_link(win, &to, &sub);
        assert!(sub.join("a.lnk").is_file() && app.model.rename.is_none());
        app.make_link(win, &to, &dir);
        let r = app.model.rename.as_ref().unwrap();
        assert_eq!((r.edit.text.as_str(), r.edit.copied()), ("a.lnk", "a"));
        assert_eq!(chosen(app), ["a.lnk"]);
        let target = crow_win32::files::link_target(&dir.join("a.lnk"));
        assert!(target.is_some_and(|t| t.ends_with("a.txt")));
    });
    h.text("Mine");
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |_, _| assert!(dir.join("Mine.lnk").is_file()));
    h.end();
}

#[test]
fn recent_is_read_on_a_thread() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("recent", &["a.txt"]);
    h.look(|app, win| {
        app.model.cwd = crate::RECENT.into();
        app.model.entries.clear();
        app.model.place = crate::places::Reading::opened();
        app.read_place(win);
        // Whatever is in it.
        let began = std::time::Instant::now();
        while app.model.place.is_new() {
            assert!(began.elapsed().as_secs() < 60, "it was never read");
            app.model.hear_place();
        }
    });
    h.end();
}

/// Names in the order shown.
fn shown(app: &App) -> Vec<String> {
    let m = &app.model;
    let names = m
        .view
        .iter()
        .map(|&i| crate::fileops::file_name(&m.entries[i].path));
    names.collect()
}

/// File operations, as the window has them once it has settled; what was begun is waited for.
fn ops_done(app: &mut App, win: Win) {
    crate::transfer::finish();
    app.on_ops_done(win);
}

fn with_ops(app: &mut App, win: Win) {
    app.ops = Some(crate::fileops::Ops::start(win, crate::FILEOP_DONE));
}

#[test]
fn letters_go_to_a_name_and_enter_opens_it() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("jump", &["apple/", "banana/", "berry/", "cherry.txt"]);
    h.look(|app, _| app.model.options.jump = true);
    h.text("be");
    h.look(|app, _| assert_eq!(chosen(app), ["berry"]));
    h.key(VK_RETURN.0);
    h.look(|app, _| assert!(app.model.cwd.ends_with("berry")));
    h.key(VK_BACK.0);
    h.look(|app, _| assert_eq!(chosen(app), ["berry"]));
    // What is typed in another folder begins a new name.
    h.text("a");
    h.look(|app, _| assert_eq!(chosen(app), ["apple"]));
    h.end();
}

#[test]
fn a_filter_then_down_and_enter() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("filter", &["apple/", "banana/", "berry/", "cherry.txt"]);
    h.text("err");
    h.look(|app, _| assert_eq!(shown(app), ["berry", "cherry.txt"]));
    h.key(VK_DOWN.0);
    h.key(VK_RETURN.0);
    h.look(|app, _| {
        assert!(app.model.cwd.ends_with("berry"));
        assert!(app.model.query.is_empty());
    });
    h.key(VK_BACK.0);
    h.look(|app, _| {
        assert_eq!(chosen(app), ["berry"]);
        assert_eq!(shown(app).len(), 4);
    });
    // A filter, and up from there: it was about the folder that was left.
    h.text("ch");
    h.alt(VK_UP.0);
    h.look(|app, _| assert!(app.model.query.is_empty()));
    h.alt(VK_LEFT.0);
    h.look(|app, _| {
        assert!(app.model.query.is_empty());
        assert_eq!(shown(app).len(), 4);
    });
    h.end();
}

#[test]
fn a_rename_is_left_or_taken() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("rename", &["sub/", "a.txt", "b.txt"]);
    let dir = h.dir.clone();
    let there = move |h: &Hands, names: &'static [&'static str]| {
        let dir = dir.clone();
        h.look(move |_, _| {
            for n in names {
                assert!(dir.join(n).exists(), "{n}");
            }
        });
    };
    // Escape: as it was.
    h.click(row(1));
    h.key(0x71);
    h.text("zzz");
    h.key(VK_ESCAPE.0);
    h.look(|app, _| {
        assert!(app.model.rename.is_none());
        assert_eq!(chosen(app), ["a.txt"]);
    });
    there(&h, &["a.txt"]);
    // A click beside the names takes it.
    h.key(0x71);
    h.text("q");
    h.click((row(0).0 + 200.0, row(6).1));
    h.look(|app, _| assert!(app.model.rename.is_none()));
    there(&h, &["q.txt", "b.txt"]);
    // Into the folder and back, for a way forward.
    h.double_click(row(0));
    h.alt(VK_LEFT.0);
    h.look(|app, _| assert_eq!(chosen(app), ["sub"]));
    // The mouse's forward button while a name is typed: it is taken, as a click would.
    h.click(row(1));
    h.key(0x71);
    h.text("r");
    h.side_button(2);
    h.look(|app, _| assert!(app.model.cwd.ends_with("sub")));
    there(&h, &["r.txt"]);
    // And Alt+Left.
    h.alt(VK_LEFT.0);
    h.click(row(1));
    h.key(0x71);
    h.text("s");
    h.alt(VK_RIGHT.0);
    h.look(|app, _| assert!(app.model.cwd.ends_with("sub")));
    there(&h, &["s.txt"]);
    h.end();
}

#[test]
fn tabs_while_a_name_is_typed() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("tabs", &["sub/", "a.txt", "b.txt"]);
    h.with(VK_CONTROL.0, b'T' as u16);
    h.look(|app, _| assert_eq!((app.model.tabs.len(), app.model.active), (2, 1)));
    h.click(row(1));
    h.key(0x71);
    h.text("x");
    // Ctrl+Tab doesn't go to the other tab with it, nor does Ctrl+W close this one.
    h.with(VK_CONTROL.0, VK_TAB.0);
    h.with(VK_CONTROL.0, b'W' as u16);
    h.look(|app, _| {
        assert_eq!((app.model.tabs.len(), app.model.active), (2, 1));
        assert_eq!(app.model.rename.as_ref().unwrap().edit.text, "x.txt");
    });
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert!(dir.join("x.txt").is_file() && app.model.rename.is_none());
        assert_eq!(chosen(app), ["x.txt"]);
    });
    // Now it does; and what was selected in each tab stays.
    h.with(VK_CONTROL.0, VK_TAB.0);
    h.look(|app, _| {
        assert_eq!(app.model.active, 0);
        assert!(chosen(app).is_empty());
        assert!(shown(app).contains(&"x.txt".to_string()));
    });
    h.with(VK_CONTROL.0, VK_TAB.0);
    h.look(|app, _| assert_eq!(chosen(app), ["x.txt"]));
    // A click on the other tab while a name is typed takes the name.
    h.key(0x71);
    h.text("y");
    h.look(|app, win| {
        let (tabs, _) = app.model.tab_rects(App::size(win));
        let r = tabs[0];
        let d = win.dpi();
        let (x, y) = (dpi::to_px(r.x + 20.0, d), dpi::to_px(r.y + r.h / 2.0, d));
        let at = (y as isize) << 16 | x as isize;
        win.post(WM_LBUTTONDOWN, 1, at);
        win.post(WM_LBUTTONUP, 0, at);
    });
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert_eq!(app.model.active, 0);
        assert!(app.model.rename.is_none());
        assert!(dir.join("y.txt").is_file());
    });
    h.end();
}

#[test]
fn copies_here_get_names_of_their_own() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("copies", &["sub/", "a.txt"]);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        with_ops(app, win);
        for _ in 0..2 {
            let items = vec![dir.join("a.txt"), dir.join("sub")];
            app.submit(win, files::FileOp::Copy, items, Some(dir.clone()), true);
            ops_done(app, win);
        }
        assert_eq!(
            shown(app),
            [
                "sub",
                "sub - Copy",
                "sub - Copy (2)",
                "a - Copy (2).txt",
                "a - Copy.txt",
                "a.txt"
            ]
        );
        // What the last one made is selected.
        let mut now = chosen(app);
        now.sort();
        assert_eq!(now, ["a - Copy (2).txt", "sub - Copy (2)"]);
    });
    h.end();
}

#[test]
fn cut_and_pasted_elsewhere_and_back() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("moves", &["sub/", "a.txt", "b.txt"]);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        with_ops(app, win);
        let items = vec![dir.join("a.txt"), dir.join("b.txt")];
        app.submit(win, files::FileOp::Move, items, Some(dir.join("sub")), true);
        ops_done(app, win);
        assert_eq!(shown(app), ["sub"]);
        assert!(dir.join("sub").join("a.txt").is_file());
    });
    h.with(VK_CONTROL.0, b'Z' as u16);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        ops_done(app, win);
        assert_eq!(shown(app), ["sub", "a.txt", "b.txt"]);
        assert!(!dir.join("sub").join("a.txt").exists());
    });
    // And again.
    h.with(VK_CONTROL.0, b'Y' as u16);
    let dir = h.dir.clone();
    h.look(move |app, win| {
        ops_done(app, win);
        assert_eq!(shown(app), ["sub"]);
        assert!(dir.join("sub").join("b.txt").is_file());
    });
    h.end();
}

#[test]
fn alt_and_arrows_go_through_the_folders() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("alt", &["one/", "two/"]);
    std::fs::create_dir_all(h.dir.join("two").join("deep")).unwrap();
    h.double_click(row(1));
    h.double_click(row(0));
    h.look(|app, _| assert!(app.model.cwd.ends_with("two\\deep")));
    h.alt(VK_UP.0);
    h.look(|app, _| {
        assert!(app.model.cwd.ends_with("two"));
        assert_eq!(chosen(app), ["deep"]);
    });
    h.alt(VK_UP.0);
    h.look(|app, _| assert_eq!(chosen(app), ["two"]));
    h.alt(VK_LEFT.0);
    h.alt(VK_LEFT.0);
    h.look(|app, _| assert!(app.model.cwd.ends_with("two\\deep")));
    h.alt(VK_RIGHT.0);
    h.look(|app, _| assert!(app.model.cwd.ends_with("two")));
    h.side_button(1);
    h.look(|app, _| assert!(app.model.cwd.ends_with("deep")));
    h.side_button(2);
    h.side_button(2);
    h.look(|app, _| assert_eq!(chosen(app), ["two"]));
    h.end();
}

#[test]
fn sorted_then_into_a_folder_and_back() {
    let _com = crow_win32::com::init_ole().unwrap();
    let many: Vec<String> = (0..80).map(|i| format!("d{i:02}/")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let h = Hands::new("sorted", &many);
    // By name, the other way around.
    h.click((row(0).0, crate::COLS_Y + 15.0));
    h.look(|app, _| assert_eq!(shown(app)[0], "d79"));
    for _ in 0..4 {
        h.key(VK_NEXT.0);
    }
    let was = Rc::new(RefCell::new((0.0, String::new())));
    let w = was.clone();
    h.look(move |app, _| {
        assert!(
            app.model.scroll > 100.0,
            "{} {:?}",
            app.model.scroll,
            chosen(app)
        );
        *w.borrow_mut() = (app.model.scroll, chosen(app)[0].clone());
    });
    h.key(VK_RETURN.0);
    let w = was.clone();
    h.look(move |app, _| {
        assert!(app.model.cwd.ends_with(&w.borrow().1));
        assert_eq!(app.model.scroll, 0.0);
    });
    for back in [true, false] {
        match back {
            true => h.key(VK_BACK.0),
            // Back into it, and forward again.
            false => {
                h.alt(VK_LEFT.0);
                h.alt(VK_RIGHT.0);
            }
        }
        let w = was.clone();
        h.look(move |app, _| {
            assert!(
                app.model.descending && app.model.sort == crate::Sort::Name,
                "{back}"
            );
            let (scroll, name) = w.borrow().clone();
            let m = &app.model;
            assert_eq!(
                chosen(app),
                [name],
                "{back} {:?} {} {:?}",
                m.cwd,
                m.scroll,
                m.selected
            );
            assert_eq!(app.model.scroll, scroll);
        });
    }
    h.end();
}

#[test]
fn characters_of_two_halves_are_typed() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("halves", &["a.txt", "b.txt"]);
    // Windows sends one outside the first plane as two WM_CHARs.
    h.text("😀");
    h.look(|app, _| assert_eq!(app.model.query, "😀"));
    h.key(VK_ESCAPE.0);
    h.click(row(0));
    h.key(0x71);
    h.text("😀 𝄞");
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert!(dir.join("😀 𝄞.txt").is_file());
        assert_eq!(chosen(app), ["😀 𝄞.txt"]);
    });
    // Found again by letters, too.
    h.look(|app, _| app.model.options.jump = true);
    h.text("😀");
    h.look(|app, _| assert_eq!(chosen(app), ["😀 𝄞.txt"]));
    h.end();
}

#[test]
fn odd_names() {
    let _com = crow_win32::com::init_ole().unwrap();
    let names = [
        "😀 smile.txt",
        "e\u{301}cole.txt",
        "日本語.txt",
        "a  b.txt",
        "x [1] (2) {3} #&;'%.txt",
        "noext",
        ".dotfile",
        "a.b.c.tar.gz",
    ];
    let h = Hands::new("odd", &names);
    let renamed =
        |h: &Hands, from: &'static str, sel: &'static str, keys: &'static str, to: &'static str| {
            h.look(move |app, win| {
                let p = app.model.cwd.join(from);
                app.model.select_path(&p);
                app.start_rename(win);
                let e = &app.model.rename.as_ref().unwrap().edit;
                assert_eq!(&e.text[e.selection()], sel, "{from}");
            });
            h.text(keys);
            h.key(VK_RETURN.0);
            let dir = h.dir.clone();
            h.look(move |app, _| {
                assert!(app.model.rename.is_none(), "{from}");
                assert!(dir.join(to).exists(), "{from} to {to}");
            });
        };
    renamed(&h, "😀 smile.txt", "😀 smile", "😀😀", "😀😀.txt");
    renamed(&h, ".dotfile", ".dotfile", "dot", "dot");
    renamed(&h, "a.b.c.tar.gz", "a.b.c.tar", "z", "z.gz");
    renamed(&h, "noext", "noext", "yes", "yes");
    renamed(
        &h,
        "x [1] (2) {3} #&;'%.txt",
        "x [1] (2) {3} #&;'%",
        "[]{}()&%$#@!",
        "[]{}()&%$#@!.txt",
    );
    // Backspace takes whole characters.
    h.look(|app, win| {
        let p = app.model.cwd.join("e\u{301}cole.txt");
        app.model.select_path(&p);
        app.start_rename(win);
    });
    h.key(VK_RIGHT.0);
    h.key(VK_HOME.0);
    h.key(VK_RIGHT.0);
    h.key(VK_RIGHT.0);
    h.key(VK_BACK.0);
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |_, _| assert!(dir.join("ecole.txt").is_file()));
    // Spaces at the start are no part of a name.
    renamed(&h, "a  b.txt", "a  b", "  c d  ", "c d  .txt");
    // Filtered by any of them.
    h.text("日本");
    h.look(|app, _| assert_eq!(shown(app), ["日本語.txt"]));
    h.end();
}

#[test]
fn long_names() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("long", &["sub/"]);
    // Past MAX_PATH with its folder.
    let long = format!("{}.txt", "L".repeat(240));
    std::fs::write(h.dir.join(&long), "x").unwrap();
    let deep = h
        .dir
        .join("sub")
        .join("M".repeat(200))
        .join("N".repeat(200));
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("in.txt"), "x").unwrap();
    h.look(|app, _| app.model.refresh());
    let l = long.clone();
    h.look(move |app, _| assert_eq!(shown(app), ["sub", l.as_str()]));
    h.click(row(1));
    h.key(0x71);
    h.key(VK_RIGHT.0);
    h.text("2");
    h.key(VK_RETURN.0);
    let (dir, l) = (h.dir.clone(), long.clone());
    h.look(move |app, win| {
        let to = format!("{}2.txt", &l[..l.len() - 4]);
        assert!(dir.join(&to).is_file(), "renamed");
        assert_eq!(chosen(app), [to.as_str()]);
        // Copied here, and into the deep folder.
        with_ops(app, win);
        let it = vec![dir.join(&to)];
        app.submit(
            win,
            files::FileOp::Copy,
            it.clone(),
            Some(dir.clone()),
            true,
        );
        ops_done(app, win);
        assert_eq!(shown(app).len(), 3, "{:?}", app.model.note);
    });
    // Into the deep one and up again.
    let d = deep.clone();
    h.look(move |app, win| app.navigate(win, |m| m.open_dir(d, true)));
    h.look(|app, _| {
        assert_eq!(shown(app), ["in.txt"], "{:?}", app.model.error);
    });
    h.click(row(0));
    h.key(0x71);
    h.text("out");
    h.key(VK_RETURN.0);
    let d = deep.clone();
    h.look(move |app, _| {
        assert!(d.join("out.txt").is_file(), "{:?}", app.model.note);
    });
    h.key(VK_BACK.0);
    h.look(|app, _| assert_eq!(chosen(app), ["N".repeat(200)]));
    h.end();
}

#[test]
fn the_folder_shown_is_deleted() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("gone", &["sub/", "a.txt"]);
    std::fs::write(h.dir.join("sub").join("in.txt"), "x").unwrap();
    h.double_click(row(0));
    h.look(|app, _| assert_eq!(shown(app), ["in.txt"]));
    let dir = h.dir.clone();
    h.look(move |_, _| {
        std::fs::remove_dir_all(dir.join("sub")).unwrap();
    });
    h.until(|app| !app.model.cwd.ends_with("sub") || app.model.entries.is_empty());
    h.look(|app, _| {
        assert!(
            !app.model.cwd.ends_with("sub"),
            "{:?} {:?}",
            app.model.cwd,
            app.model.error
        );
        assert_eq!(shown(app), ["a.txt"]);
    });
    h.end();
}

#[test]
fn a_file_renamed_by_another_program_stays_selected() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("other", &["a.txt", "b.txt", "c.txt"]);
    h.click(row(1));
    let dir = h.dir.clone();
    h.look(move |app, win| {
        app.rewatch(win);
        std::fs::rename(dir.join("b.txt"), dir.join("d.txt")).unwrap();
    });
    h.until(|app| shown(app).contains(&"d.txt".to_string()));
    h.look(|app, _| assert_eq!(chosen(app), ["d.txt"]));
    h.end();
}

#[test]
fn a_new_folder_while_a_filter_is_typed() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("newfilter", &["a.txt", "b.txt"]);
    h.text("b");
    h.look(|app, _| assert_eq!(shown(app), ["b.txt"]));
    h.step(Step::Hold(VK_SHIFT.0, true));
    h.with(VK_CONTROL.0, b'N' as u16);
    h.step(Step::Hold(VK_SHIFT.0, false));
    // It is seen while it is named.
    h.look(|app, _| {
        assert!(app.model.rename.is_some());
        assert_eq!(chosen(app), ["New folder"]);
    });
    h.text("Mine");
    h.key(VK_RETURN.0);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert!(dir.join("Mine").is_dir());
        assert_eq!(chosen(app), ["Mine"]);
    });
    h.end();
}

#[test]
fn a_rename_undone_and_done_again() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("undo", &["a.txt", "b.txt"]);
    h.click(row(0));
    h.key(0x71);
    h.text("c");
    h.key(VK_RETURN.0);
    h.with(VK_CONTROL.0, b'Z' as u16);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert!(dir.join("a.txt").is_file() && !dir.join("c.txt").exists());
        assert_eq!(chosen(app), ["a.txt"]);
    });
    h.with(VK_CONTROL.0, b'Y' as u16);
    let dir = h.dir.clone();
    h.look(move |app, _| {
        assert!(dir.join("c.txt").is_file());
        assert_eq!(chosen(app), ["c.txt"]);
    });
    h.end();
}

#[test]
fn ten_thousand_files() {
    const N: usize = 10_000;
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("many", &["sub/"]);
    for i in 0..N {
        std::fs::write(h.dir.join(format!("f{i:05}.txt")), "x".repeat(i % 7)).unwrap();
    }
    let began = Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    let clock = move |h: &Hands, what: &'static str, most_ms: u128| {
        let b = began.clone();
        h.look(move |_, _| b.set(std::time::Instant::now()));
        let b = began.clone();
        (what, most_ms, b)
    };
    let took =
        |h: &Hands,
         (what, most, b): (&'static str, u128, Rc<std::cell::Cell<std::time::Instant>>)| {
            h.look(move |_, _| {
                let ms = b.get().elapsed().as_millis();
                eprintln!("{what}: {ms} ms");
                assert!(ms <= most, "{what} took {ms} ms");
            });
        };
    let c = clock(&h, "read", 3000);
    h.key(VK_F5.0);
    took(&h, c);
    h.look(|app, _| assert_eq!(app.model.view.len(), N + 1));
    let c = clock(&h, "all", 1000);
    h.with(VK_CONTROL.0, b'A' as u16);
    took(&h, c);
    h.look(|app, _| assert_eq!(app.model.selection().len(), N + 1));
    let c = clock(&h, "end", 500);
    h.key(VK_END.0);
    h.post(WM_PAINT, 0, (0.0, 0.0));
    took(&h, c);
    h.look(|app, win| {
        assert_eq!(chosen(app), [format!("f{:05}.txt", N - 1)]);
        assert_eq!(app.model.scroll, app.model.max_scroll(App::size(win)));
    });
    let c = clock(&h, "filter", 1000);
    h.text("9999");
    took(&h, c);
    h.look(|app, _| assert_eq!(shown(app), ["f09999.txt"]));
    let c = clock(&h, "all again", 1000);
    h.key(VK_ESCAPE.0);
    took(&h, c);
    let c = clock(&h, "by size", 1000);
    h.look(|app, win| {
        let cols = app.model.columns(App::size(win));
        let r = cols.iter().find(|c| c.0 == crate::Sort::Size).unwrap().1;
        let d = win.dpi();
        let (x, y) = (
            dpi::to_px(r.x + 20.0, d),
            dpi::to_px(crate::COLS_Y + 15.0, d),
        );
        let at = (y as isize) << 16 | x as isize;
        win.post(WM_LBUTTONDOWN, 1, at);
        win.post(WM_LBUTTONUP, 0, at);
    });
    took(&h, c);
    h.look(|app, _| {
        assert_eq!(app.model.view.len(), N + 1);
        assert_eq!(app.model.sort, crate::Sort::Size, "{:?}", app.model.sort);
    });
    // Into a folder and back: where one was.
    h.key(VK_HOME.0);
    h.key(VK_RETURN.0);
    let c = clock(&h, "back", 1000);
    h.key(VK_BACK.0);
    took(&h, c);
    h.look(|app, _| assert_eq!(chosen(app), ["sub"]));
    h.end();
}

/// The folder tree of the sidebar, on a pin of the test's own folder (not saved).
mod tree {
    use super::*;
    use crate::tree::{Fold, Node};
    use crate::{App, SideLine};

    fn pinned(dir: &std::path::Path) -> Node {
        Node::top("Pinned", dir)
    }

    fn node(dir: &std::path::Path, path: &str) -> Node {
        Node {
            section: "Pinned",
            root: dir.to_path_buf(),
            path: dir.join(path),
        }
    }

    /// A click on line `i` of the sidebar: on its chevron, or its name.
    fn click_line(app: &App, win: Win, i: usize, chevron: bool) {
        let r = app.model.side_rows()[i];
        let depth = app.model.twig_at(i).map_or(0, |t| t.depth);
        let x = match chevron {
            true => r.x + crate::indent(depth) + 2.0 + crate::tree::CHEVRON_W / 2.0,
            false => r.x + 80.0,
        };
        let d = win.dpi();
        let at = |x: f32, y: f32| (dpi::to_px(y, d) as isize) << 16 | dpi::to_px(x, d) as isize;
        let at = at(x, r.y + 12.0);
        win.post(WM_LBUTTONDOWN, 1, at);
        win.post(WM_LBUTTONUP, 0, at);
    }

    fn line(app: &App, n: &Node) -> usize {
        app.model
            .line_of(n)
            .unwrap_or_else(|| panic!("no line {n:?}"))
    }

    /// The names of the tree's lines after line `i` that are deeper.
    fn under(app: &App, i: usize) -> Vec<String> {
        let depth = app.model.twig_at(i).unwrap().depth;
        let mut out = Vec::new();
        for l in &app.model.sidebar[i + 1..] {
            match l {
                SideLine::Place(p) if p.twig.as_ref().unwrap().depth > depth => {
                    out.push(p.label.clone())
                }
                _ => break,
            }
        }
        out
    }

    fn with_tree(h: &Hands, expand_open: bool) {
        let dir = h.dir.clone();
        h.look(move |app, _| {
            app.model.pins = vec![dir];
            app.model.options.tree = true;
            app.model.options.expand_open = expand_open;
            app.model.residebar();
        });
    }

    #[test]
    fn folders_open_and_close() {
        let _com = crow_win32::com::init_ole().unwrap();
        let h = Hands::new("tree", &["b/", "a/", "a/y/", "a/x/", "a/x/deep/", "c.txt"]);
        with_tree(&h, false);
        let dir = h.dir.clone();
        h.look(move |app, win| {
            let i = line(app, &pinned(&dir));
            assert_eq!(app.model.twig_at(i).unwrap().fold, Fold::Closed);
            assert!(under(app, i).is_empty());
            click_line(app, win, i, true);
        });
        // Read on a thread: folders only, in order; "a" has more in it, "b" not.
        let dir = h.dir.clone();
        h.until(move |app| app.model.line_of(&node(&dir, "a")).is_some());
        let dir = h.dir.clone();
        h.look(move |app, win| {
            let i = line(app, &pinned(&dir));
            assert_eq!(under(app, i), ["a", "b"]);
            assert_eq!(app.model.twig_at(i).unwrap().fold, Fold::Open);
            let a = line(app, &node(&dir, "a"));
            assert_eq!(app.model.twig_at(a).unwrap().fold, Fold::Closed);
            let b = line(app, &node(&dir, "b"));
            assert_eq!(app.model.twig_at(b).unwrap().fold, Fold::Leaf);
            assert_eq!(app.model.cwd, dir, "the chevron opens nothing");
            // Something dragged here can be dropped on them.
            let zones = app.model.drop_zones(App::size(win), 96, &[]);
            assert!(zones.iter().any(|z| z.folder == dir.join("a")));
            // A click on the name opens the folder; the keys are in the tree now.
            click_line(app, win, a, false);
        });
        let dir = h.dir.clone();
        h.look(move |app, _| {
            assert_eq!(app.model.cwd, dir.join("a"));
            assert!(app.model.tree.keys);
            assert_eq!(app.model.shown_line(), app.model.line_of(&node(&dir, "a")));
        });
        // Right opens it, Down goes to its first folder, which is opened when the keys rest.
        h.key(VK_RIGHT.0);
        let dir = h.dir.clone();
        h.until(move |app| app.model.line_of(&node(&dir, "a\\x")).is_some());
        let dir = h.dir.clone();
        h.look(move |app, _| {
            let a = line(app, &node(&dir, "a"));
            assert_eq!(under(app, a), ["x", "y"]);
        });
        h.key(VK_DOWN.0);
        let dir = h.dir.clone();
        h.until(move |app| app.model.cwd == dir.join("a").join("x"));
        // Down and Up again: where it was, so nothing is opened.
        h.key(VK_DOWN.0);
        h.key(VK_UP.0);
        h.key(VK_RETURN.0);
        let dir = h.dir.clone();
        h.look(move |app, _| assert_eq!(app.model.cwd, dir.join("a").join("x")));
        // Left: to the folder it is in; Left again closes that.
        h.key(VK_LEFT.0);
        let dir = h.dir.clone();
        h.look(move |app, _| {
            assert_eq!(app.model.tree.cursor, Some(node(&dir, "a")));
        });
        h.key(VK_LEFT.0);
        let dir = h.dir.clone();
        h.look(move |app, win| {
            let a = line(app, &node(&dir, "a"));
            assert!(under(app, a).is_empty());
            assert_eq!(app.model.twig_at(a).unwrap().fold, Fold::Closed);
            // A double click opens it again.
            let r = app.model.side_rows()[a];
            let d = win.dpi();
            let at =
                (dpi::to_px(r.y + 12.0, d) as isize) << 16 | dpi::to_px(r.x + 80.0, d) as isize;
            win.post(WM_LBUTTONDOWN, 1, at);
            win.post(WM_LBUTTONUP, 0, at);
            win.post(WM_LBUTTONDBLCLK, 1, at);
            win.post(WM_LBUTTONUP, 0, at);
        });
        let dir = h.dir.clone();
        h.until(move |app| app.model.line_of(&node(&dir, "a\\y")).is_some());
        // A click in the list: the keys go back to it.
        h.click(row(0));
        h.look(|app, _| assert!(!app.model.tree.keys));
        h.key(VK_DOWN.0);
        let dir = h.dir.clone();
        h.look(move |app, _| {
            assert_eq!(app.model.cwd, dir.join("a"), "the tree didn't take it");
            // The pin closes; what was open in it stays so.
            let i = line(app, &pinned(&dir));
            assert!(app.model.toggle_twig(i));
            assert!(under(app, i).is_empty());
            assert!(app.model.toggle_twig(i));
            assert_eq!(under(app, i), ["a", "x", "y", "b"]);
        });
        h.end();
    }

    #[test]
    fn it_opens_down_to_the_folder_shown() {
        let _com = crow_win32::com::init_ole().unwrap();
        let h = Hands::new("follow", &["a/", "a/x/", "a/x/deep/", "b/"]);
        with_tree(&h, true);
        // Into a, then x, by the list.
        h.double_click(row(0));
        h.double_click(row(0));
        let dir = h.dir.clone();
        h.until(move |app| app.model.line_of(&node(&dir, "a\\x\\deep")).is_some());
        let dir = h.dir.clone();
        h.look(move |app, _| {
            assert_eq!(app.model.cwd, dir.join("a").join("x"));
            assert_eq!(
                app.model.shown_line(),
                app.model.line_of(&node(&dir, "a\\x"))
            );
            let i = line(app, &pinned(&dir));
            assert_eq!(under(app, i), ["a", "x", "deep", "b"]);
            assert!(!app.model.tree.keys, "the list keeps the keys");
        });
        // Turned off: the sidebar is as it always was.
        h.look(|app, _| {
            app.model.options.tree = false;
            app.model.residebar();
            let tree = app.model.sidebar.iter().any(|l| match l {
                SideLine::Place(p) => p.twig.is_some(),
                SideLine::Header(_) => false,
            });
            assert!(!tree);
        });
        h.end();
    }
}

/// Windows' preview handler for a font, in a window that is never shown: it is asked for, it
/// shows the font, goes when something else is selected, and lets go of the file before it
/// is renamed.
#[test]
#[ignore = "starts Windows' preview handler host, prevhost.exe"]
fn a_font_is_shown_by_its_preview_handler() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("handler", &["a.txt", "b.ttf"]);
    let font = h.dir.join("b.ttf");
    std::fs::copy(r"C:\Windows\Fonts\arial.ttf", &font).unwrap();
    h.look(|app, _| {
        app.model.preview_on = true;
        app.model.options.previewers = true;
    });
    h.click(row(1));
    h.post(WM_PAINT, 0, (0.0, 0.0));
    let f = font.clone();
    h.look(move |app, _| {
        let p = app.model.preview.as_ref().expect("a preview");
        assert_eq!(p.path, f);
        assert!(p.handler.is_some(), "Windows' font previewer is registered");
    });
    let f = font.clone();
    let shown = move |app: &mut App| matches!(&app.rich, Some(Ok(r)) if r.shows(&f));
    h.until(shown.clone());
    // Text is ours: the handler's window goes at once.
    h.click(row(0));
    h.post(WM_PAINT, 0, (0.0, 0.0));
    h.look(|app, _| {
        let Some(Ok(r)) = &app.rich else {
            panic!("the host stays");
        };
        assert!(!r.busy());
        assert!(app.model.preview.as_ref().unwrap().handler.is_none());
    });
    // Back to the font, and it is renamed: the handler lets go of it first.
    h.click(row(1));
    h.post(WM_PAINT, 0, (0.0, 0.0));
    h.until(shown);
    let f = font.clone();
    h.look(move |app, _| {
        app.let_go_of(std::slice::from_ref(&f));
        let Some(Ok(r)) = &app.rich else {
            panic!("the host stays");
        };
        assert!(!r.busy());
        let to = f.with_file_name("c.ttf");
        std::fs::rename(&f, &to).expect("not in use");
    });
    h.end();
}

/// Where a field of the details strip is shown, its value; `star`: its star 1 to 5.
fn field_at(app: &App, win: Win, name: &str, star: u32) -> (f32, f32) {
    let f = &app.model.fields.list;
    let i = f.iter().position(|f| f.d.name == name);
    let i = i.unwrap_or_else(|| panic!("no {name} in {f:#?}"));
    let cells = app.model.strip_cells(App::size(win));
    let c = cells.into_iter().find(|c| c.field == Some(i));
    let at = c.unwrap_or_else(|| panic!("{name} isn't shown")).at;
    match star {
        0 => (at.x + 3.0, at.y + 9.0),
        n => (at.x + (n as f32 - 0.5) * crate::strip::STAR, at.y + 9.0),
    }
}

/// A click posted from a check: it comes before the next step.
fn click_now(win: Win, (x, y): (f32, f32)) {
    let d = win.dpi();
    let (x, y) = (dpi::to_px(x, d) as isize, dpi::to_px(y, d) as isize);
    win.post(WM_LBUTTONDOWN, 1, y << 16 | x & 0xFFFF);
    win.post(WM_LBUTTONUP, 0, y << 16 | x & 0xFFFF);
}

/// What the file says, as Windows reads it.
fn said(path: &std::path::Path, name: &str) -> crow_win32::details::Detail {
    let all = crow_win32::details::read(path).unwrap();
    all.into_iter().find(|d| d.name == name).unwrap()
}

/// The strip has read what is selected, and written what it was told to.
fn settled(app: &mut App) -> bool {
    // (What painting does: the window is never shown.)
    app.model.update_preview(96);
    app.model.update_fields();
    let f = &app.model.fields;
    !f.reading && f.saving == 0 && !f.list.is_empty()
}

#[test]
fn details_are_changed_in_the_strip() {
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("strip-fields", &["a.mp3", "b.mp3"]);
    let (a, b) = (h.dir.join("a.mp3"), h.dir.join("b.mp3"));
    for p in [&a, &b] {
        std::fs::write(p, crate::fields::song()).unwrap();
    }
    h.look(|app, _| app.model.options.strip = true);
    h.click(row(0));
    h.until(settled);
    // A click on the album, a new one typed, Enter.
    h.look(|app, win| click_now(win, field_at(app, win, "System.Music.AlbumTitle", 0)));
    h.look(|app, _| {
        let e = app.model.fields.editing.as_ref().expect("typing");
        assert_eq!(e.edit.copied(), "Sea songs");
    });
    h.text("Deep sea 😀");
    h.key(VK_RETURN.0);
    h.until(settled);
    let at = a.clone();
    h.look(move |app, _| {
        assert!(app.model.fields.editing.is_none());
        assert_eq!(said(&at, "System.Music.AlbumTitle").text, "Deep sea 😀");
        assert!(app.model.note.is_none(), "{:?}", app.model.note);
    });
    // Esc: nothing changes.
    h.look(|app, win| click_now(win, field_at(app, win, "System.Music.Artist", 0)));
    h.text("Nope");
    h.key(VK_ESCAPE.0);
    h.until(settled);
    let at = a.clone();
    h.look(move |app, _| {
        assert!(app.model.fields.editing.is_none());
        assert_eq!(said(&at, "System.Music.Artist").text, "Ida; Ole");
    });
    // Not a number: said, and typing goes on.
    h.look(|app, win| click_now(win, field_at(app, win, "System.Media.Year", 0)));
    h.text("soon");
    h.key(VK_RETURN.0);
    h.look(|app, _| {
        assert!(app.model.fields.editing.is_some());
        let note = app.model.note.take().unwrap().0;
        assert!(note.contains("whole number"), "{note}");
    });
    h.key(VK_ESCAPE.0);
    // A click elsewhere keeps what was typed: in the file that was selected.
    h.look(|app, win| click_now(win, field_at(app, win, "System.Music.Artist", 0)));
    h.text("Sand; Sun");
    h.click(row(1));
    h.until(settled);
    let (at, bt) = (a.clone(), b.clone());
    h.look(move |app, _| {
        assert_eq!(app.model.fields.of, std::slice::from_ref(&bt));
        assert_eq!(said(&at, "System.Music.Artist").text, "Sand; Sun");
        assert_eq!(said(&bt, "System.Music.Artist").text, "Ida; Ole");
    });
    // Four stars, and again: none.
    h.look(|app, win| click_now(win, field_at(app, win, "System.Rating", 4)));
    h.until(settled);
    let bt = b.clone();
    h.look(move |app, win| {
        assert_eq!(said(&bt, "System.Rating").stars, 75);
        click_now(win, field_at(app, win, "System.Rating", 4));
    });
    h.until(settled);
    let bt = b.clone();
    h.look(move |_, _| assert_eq!(said(&bt, "System.Rating").stars, 0));
    // Both: what they have the same, and one year for both.
    h.with(VK_CONTROL.0, b'A' as u16);
    h.until(|app| settled(app) && app.model.fields.of.len() == 2);
    h.look(|app, win| {
        let artist = app
            .model
            .fields
            .list
            .iter()
            .find(|f| f.d.name == "System.Music.Artist");
        assert!(artist.unwrap().mixed, "Sand and Ida");
        click_now(win, field_at(app, win, "System.Media.Year", 0));
    });
    h.text("1999");
    h.key(VK_RETURN.0);
    h.until(settled);
    let (at, bt) = (a.clone(), b.clone());
    h.look(move |_, _| {
        assert_eq!(said(&at, "System.Media.Year").text, "1999");
        assert_eq!(said(&bt, "System.Media.Year").text, "1999");
        // The artists stay their own.
        assert_eq!(said(&at, "System.Music.Artist").text, "Sand; Sun");
    });
    h.end();
}

#[test]
fn a_file_in_use_is_left_whole_and_said() {
    use std::os::windows::fs::OpenOptionsExt;
    let _com = crow_win32::com::init_ole().unwrap();
    let h = Hands::new("strip-busy", &["a.mp3"]);
    let a = h.dir.join("a.mp3");
    std::fs::write(&a, crate::fields::song()).unwrap();
    let before = std::fs::read(&a).unwrap();
    h.look(|app, _| app.model.options.strip = true);
    h.click(row(0));
    h.until(settled);
    let at = a.clone();
    let open: std::rc::Rc<RefCell<Option<std::fs::File>>> = Default::default();
    let held = open.clone();
    h.look(move |app, win| {
        // Others may read it, as a player does, but not write.
        let f = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&at);
        *held.borrow_mut() = Some(f.unwrap());
        click_now(win, field_at(app, win, "System.Music.AlbumTitle", 0));
    });
    h.text("Busy");
    h.key(VK_RETURN.0);
    h.until(settled);
    let at = a.clone();
    h.look(move |app, _| {
        open.borrow_mut().take();
        let note = app.model.note.take().unwrap().0;
        assert!(note.contains("another program has it open"), "{note}");
        assert_eq!(std::fs::read(&at).unwrap(), before);
        // What is shown is what the file says.
        let album = app
            .model
            .fields
            .list
            .iter()
            .find(|f| f.d.name == "System.Music.AlbumTitle");
        assert_eq!(album.unwrap().shown(), "Sea songs");
    });
    h.end();
}
