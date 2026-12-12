//! Tests that do with a window what hands do: it gets the messages of the mouse and the
//! keyboard, and is never shown.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;

use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, dpi};

use crate::{App, Model, ViewMode};

/// Posted: the next of the checks.
const LOOK: u32 = WM_APP + 900;

type Check = Box<dyn FnOnce(&mut App, Win)>;

/// The window, which lets the test look into it between two messages.
struct Probe {
    app: App,
    checks: Rc<RefCell<VecDeque<Check>>>,
}

impl WindowHandler for Probe {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if m.id != LOOK {
            return self.app.on_message(win, m);
        }
        let check = self.checks.borrow_mut().pop_front();
        if let Some(check) = check {
            check(&mut self.app, win);
        }
        Some(0)
    }
}

struct Hands {
    window: Window,
    _class: WindowClass,
    checks: Rc<RefCell<VecDeque<Check>>>,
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
        let checks: Rc<RefCell<VecDeque<Check>>> = Default::default();
        let probe = Probe {
            app: App::new(model, None),
            checks: checks.clone(),
        };
        let window = Window::create(&class, &opts, Box::new(probe)).unwrap();
        Self {
            window,
            _class: class,
            checks,
            dir,
        }
    }

    fn win(&self) -> Win {
        self.window.win()
    }

    fn post(&self, id: u32, wparam: usize, (x, y): (f32, f32)) {
        let d = self.win().dpi();
        let (x, y) = (dpi::to_px(x, d) as isize, dpi::to_px(y, d) as isize);
        self.win().post(id, wparam, y << 16 | x & 0xFFFF);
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
        self.win().post(WM_KEYDOWN, vk as usize, 0);
    }

    fn text(&self, s: &str) {
        for c in s.chars() {
            self.win().post(WM_CHAR, c as usize, 0);
        }
    }

    fn look(&self, f: impl FnOnce(&mut App, Win) + 'static) {
        self.checks.borrow_mut().push_back(Box::new(f));
        self.win().post(LOOK, 0, 0);
    }

    /// Everything that was posted happens; the window closes.
    fn end(self) {
        self.win().post(WM_CLOSE, 0, 0);
        msg::run_message_loop();
        assert!(self.checks.borrow().is_empty(), "all was looked at");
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
    h.win().post(WM_XBUTTONUP, 1 << 16, 0);
    h.look(|app, _| assert!(app.model.cwd.ends_with("b")));
    h.click(row(0));
    h.win().post(WM_XBUTTONUP, 1 << 16, 0);
    h.look(|app, _| assert_eq!(chosen(app), ["b"]));
    h.win().post(WM_XBUTTONUP, 2 << 16, 0);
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
    h.win().post(WM_SYSKEYDOWN, VK_UP.0 as usize, 0);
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
    h.key(VK_BACK.0);
    h.text("\u{8}");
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
        win.post(LOOK, 0, 0);
    });
    h.checks.borrow_mut().push_back(Box::new(|app, win| {
        let most = app.model.max_scroll(App::size(win));
        assert!(most > 500.0 && app.model.scroll == most);
        assert!(app.model.bar_held.is_none() && chosen(app).is_empty());
        win.post(WM_CLOSE, 0, 0);
    }));
    msg::run_message_loop();
    let Hands {
        window,
        dir,
        checks,
        ..
    } = h;
    assert!(checks.borrow().is_empty());
    drop(window);
    let _ = std::fs::remove_dir_all(dir);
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
