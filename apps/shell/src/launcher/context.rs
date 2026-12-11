//! The menu of a tile of the launcher, with the right button or the menu key: to run a
//! program as an administrator, see where it is, pin it to the dock or remove it.
//!
//! The list of apps doesn't say where a program is; its shortcut in the Start menu's folders
//! does, which a thread looks for before the menu opens.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use crow_ui::menu::{self, Entry};
use crow_win32::msg::*;
use crow_win32::{Hwnd, Win, Window, WindowClass, dpi, files, shell};

use super::{Launcher, M_SIDE};
use crate::pins::{self, Pin};
use crate::{opening, programs, quick};

const MENU_CLASS: &str = "CrowShell.LauncherMenu";
/// Where a program is was found out.
pub const FOUND: u32 = WM_APP + 25;
/// While the menu is open: whether the user went elsewhere from there.
pub const TIMER: usize = 1;
const LOOK_MS: u32 = 250;

const MI_ADMIN: usize = 1;
const MI_WHERE: usize = 2;
const MI_DOCK: usize = 3;
const MI_UNINSTALL: usize = 4;
const MI_COPY: usize = 5;

/// What the menu is about.
struct About {
    name: String,
    parsing: String,
    /// The file, or the program's shortcut.
    file: Option<PathBuf>,
    /// What goes on the dock.
    pin: Option<Pin>,
    pinned: bool,
    at: (i32, i32),
}

/// What a tile's thread finds out.
type Findings = (Option<PathBuf>, Option<Pin>);

impl About {
    fn is_file(&self) -> bool {
        self.parsing.starts_with("file:")
    }
}

#[derive(Default)]
pub struct Context {
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    open: bool,
    about: Option<About>,
    found: Option<Receiver<Findings>>,
}

impl Context {
    /// Whether this window is the menu, which is open over the launcher.
    pub fn is_menu(&self, h: Option<Hwnd>) -> bool {
        let menu = self.menu.as_ref().map(|(w, _, _)| w.win().hwnd());
        self.open && h.is_some() && h == menu
    }

    pub fn closed(&mut self) {
        self.open = false;
    }
}

/// The file behind a tile, or the program's shortcut. Reads the disk: on a thread.
fn file_of(name: &str, parsing: &str) -> Option<PathBuf> {
    let file = parsing.strip_prefix("file:").unwrap_or(parsing);
    if Path::new(file).is_absolute() {
        return Some(PathBuf::from(file));
    }
    let all = programs::flat(&programs::tree());
    let called = |n: &str| n.eq_ignore_ascii_case(name);
    let shown = |p: &Path| files::display_name(&p.to_string_lossy());
    let found = all.iter().find(|(n, _)| called(n)).or_else(|| {
        all.iter()
            .find(|(_, p)| shown(p).as_deref().is_some_and(called))
    });
    found.map(|(_, p)| p.clone())
}

/// What a tile's app is on the dock: its program or file; of a Store app, its program in the
/// package, where CrowShell can start that. On a thread, with COM.
fn pin_for(name: &str, parsing: &str, file: Option<&Path>) -> Option<Pin> {
    let store = !parsing.starts_with("file:") && parsing.contains('!');
    match store
        .then(|| crow_win32::storeapps::program(parsing))
        .flatten()
    {
        Some(path) => Some(Pin {
            path,
            name: name.into(),
        }),
        None => file.map(quick::pin_of),
    }
}

fn entries(a: &About) -> Vec<Entry> {
    let item = |id, glyph, label: &str| Entry::Item {
        id,
        glyph,
        label: label.into(),
        danger: false,
    };
    let mut v = vec![Entry::Header(a.name.clone())];
    if !a.is_file() || a.parsing.to_lowercase().ends_with(".exe") {
        v.push(item(MI_ADMIN, '\u{E7EF}', "Run as administrator"));
    }
    if a.file.is_some() {
        v.push(item(MI_WHERE, '\u{E838}', "Open its folder"));
        if a.is_file() {
            v.push(item(MI_COPY, '\u{E8C8}', "Copy its path"));
        }
    }
    if a.pin.is_some() {
        v.push(match a.pinned {
            true => item(MI_DOCK, '\u{E77A}', "Unpin from the dock"),
            false => item(MI_DOCK, '\u{E718}', "Pin to the dock"),
        });
    }
    if !a.is_file() {
        v.push(Entry::Separator);
        v.push(item(MI_UNINSTALL, '\u{E74D}', "Uninstall\u{2026}"));
    }
    v
}

impl Launcher {
    /// The middle of a tile, on the screen.
    pub(super) fn middle_of(&self, win: Win, result: usize) -> Option<(i32, i32)> {
        let (rect, t, d) = (self.rect?, self.model.tile(result), win.dpi());
        Some((
            rect.left + dpi::to_px(M_SIDE + t.x + t.w / 2.0, d),
            rect.top + dpi::to_px(M_SIDE + t.y + t.h / 2.0, d),
        ))
    }

    /// Opens the menu of a tile at a point of the screen, as soon as it is known what goes
    /// on it.
    pub(super) fn context(&mut self, win: Win, result: usize, at: (i32, i32)) {
        let Some(item) = self.model.item(result) else {
            return;
        };
        // A page of Settings, or the answer to a sum.
        if item.glyph.is_some() {
            return;
        }
        let name = String::from_utf16_lossy(&item.name);
        let parsing = item.parsing.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.context.found = Some(rx);
        self.context.about = Some(About {
            name: name.clone(),
            parsing: parsing.clone(),
            file: None,
            pin: None,
            pinned: false,
            at,
        });
        let look = move || {
            let _com = crow_win32::com::init_sta();
            let file = file_of(&name, &parsing);
            let pin = pin_for(&name, &parsing, file.as_deref());
            let _ = tx.send((file, pin));
            win.post(FOUND, 0, 0);
        };
        let started = std::thread::Builder::new()
            .name("launcher-menu".into())
            .spawn(look);
        if started.is_err() {
            self.context_found(win);
        }
    }

    /// The thread has answered.
    pub(super) fn context_found(&mut self, win: Win) {
        let Some(rx) = self.context.found.take() else {
            return;
        };
        let (file, pin) = rx.try_recv().unwrap_or_default();
        let Some(about) = self.context.about.as_mut().filter(|_| self.visible) else {
            return;
        };
        about.file = file;
        about.pin = pin;
        about.pinned = about.pin.as_ref().is_some_and(|p| {
            let key = p.key();
            pins::load().iter().any(|p| p.key() == key)
        });
        let (entries, at) = (entries(about), about.at);
        if self.context.menu.is_none() {
            let made = crate::create_panel(MENU_CLASS, "CrowShell launcher menu", menu::Menu::new);
            match made {
                Ok(m) => self.context.menu = Some(m),
                Err(e) => eprintln!("launcher: no menu: {e}"),
            }
        }
        let Some((w, _, mailbox)) = &self.context.menu else {
            return;
        };
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        self.context.open = true;
        w.win().post(menu::SHOW, 0, 0);
        win.set_timer(TIMER, LOOK_MS);
    }

    /// The menu is gone: so is the launcher, unless the user is back in it.
    pub(super) fn watch_context(&mut self, win: Win) {
        let menu = self.context.menu.as_ref();
        if !menu.is_some_and(|(w, _, _)| w.win().hwnd().is_visible()) {
            win.kill_timer(TIMER);
            self.context.open = false;
            if crow_win32::hwnd::foreground() != Some(win.hwnd()) {
                self.hide(win);
            }
        }
    }

    pub(super) fn context_picked(&mut self, win: Win, id: usize) {
        self.context.open = false;
        let Some(a) = self.context.about.take() else {
            return;
        };
        match id {
            MI_ADMIN => {
                self.hide(win);
                let what = match a.parsing.strip_prefix("file:") {
                    Some(file) => file.to_string(),
                    None => shell::app_target(&a.parsing),
                };
                if let Err(e) = opening::run_as(&what, "") {
                    crate::failed(&a.name, &e);
                }
            }
            MI_WHERE => {
                self.hide(win);
                let Some(f) = a.file else { return };
                let real = files::link_target(&f).unwrap_or(f);
                let files = format!("crowshell-files.exe --select \"{}\"", real.display());
                if let Err(e) = crate::open_companion_args(&files, "") {
                    crate::failed(&a.name, &e);
                }
            }
            MI_COPY => {
                let path = a.file.unwrap_or_default();
                if let Err(e) = crow_win32::clipboard::set_text(win, &path.to_string_lossy()) {
                    eprintln!("launcher: not copied: {e}");
                }
            }
            MI_DOCK => {
                let Some(pin) = a.pin else { return };
                let mut all = pins::load();
                let before = all.len();
                all.retain(|p| p.key() != pin.key());
                if all.len() == before {
                    all.push(pin);
                }
                pins::save(&all);
                if let Some(dock) = crate::multitask::dock() {
                    dock.post(crate::PINS_CHANGED, 0, 0);
                }
            }
            MI_UNINSTALL => {
                self.hide(win);
                let apps = "crowshell-settings.exe apps";
                if let Err(e) = crate::open_companion_args(apps, "ms-settings:") {
                    crate::failed("Installed apps", &e);
                }
            }
            _ => {}
        }
        if self.visible {
            win.show_and_activate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_where_it_is() {
        let f = file_of("x", r"file:D:\a\x.txt");
        assert_eq!(f.as_deref(), Some(Path::new(r"D:\a\x.txt")));
        let f = file_of("X", r"C:\Program Files\X\x.exe");
        assert_eq!(f.as_deref(), Some(Path::new(r"C:\Program Files\X\x.exe")));
    }

    #[test]
    fn what_goes_on_the_menu() {
        let labels = |parsing: &str, file: bool| -> Vec<usize> {
            let a = About {
                name: "x".into(),
                parsing: parsing.into(),
                file: file.then(|| PathBuf::from("x")),
                pin: file.then(|| Pin {
                    path: "x".into(),
                    name: "x".into(),
                }),
                pinned: false,
                at: (0, 0),
            };
            let id = |e: &Entry| match e {
                Entry::Item { id, .. } => Some(*id),
                _ => None,
            };
            entries(&a).iter().filter_map(id).collect()
        };
        let app = labels("Microsoft.App!App", false);
        assert_eq!(app, [MI_ADMIN, MI_UNINSTALL]);
        // A Store app has no file, but may be pinned.
        let a = About {
            name: "x".into(),
            parsing: "Microsoft.App!App".into(),
            file: None,
            pin: Some(Pin {
                path: r"C:\Program Files\WindowsApps\App_1_x64__id\app.exe".into(),
                name: "x".into(),
            }),
            pinned: true,
            at: (0, 0),
        };
        let unpin = |e: &Entry| matches!(e, Entry::Item { id: MI_DOCK, label, .. } if label.starts_with("Unpin"));
        assert!(entries(&a).iter().any(unpin));
        let app = labels(r"C:\x.lnk", true);
        assert_eq!(app, [MI_ADMIN, MI_WHERE, MI_DOCK, MI_UNINSTALL]);
        let doc = labels(r"file:C:\x.txt", true);
        assert_eq!(doc, [MI_WHERE, MI_COPY, MI_DOCK]);
        assert_eq!(labels(r"file:C:\x.EXE", true)[0], MI_ADMIN);
    }
}
