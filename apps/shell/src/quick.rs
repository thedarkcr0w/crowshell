//! Quick Launch: files, folders and links on the dock, not only apps. Dropping something on
//! the dock pins it there; dropping it on an app opens it with that app, and holding it over
//! one brings the app's window forward. A pinned folder opens as a menu of what is in it,
//! folders in it as menus of their own (Windows XP's toolbars).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crow_render::{Pixels, Renderer};
use crow_ui::menu::{Entry, Fill, Picture};
use crow_win32::dragdrop::{self, DropState, Registration, Zone};
use crow_win32::{PxRect, Win, files, shortcut};

use crate::layout::{Hit, Layout};
use crate::pins::{self, Pin};
use crate::{App, TIMER_HOLD};

/// To the dock: something is dragged over it, or was dropped on it.
pub const DROP: u32 = crow_win32::msg::WM_APP + 171;

/// Items of a folder's menu: `ITEM` + an index into what was listed.
pub const ITEM: usize = 10_000;

/// What the parts of the dock are called as places to drop something: no real folders.
const PIN: &str = "crowshell-pin";
const APP: &str = "crowshell-app-";

/// Holding something over an app this long brings its window forward.
pub const HOLD_MS: u32 = 700;
const ICON: u32 = 16;
/// The most entries of one folder.
const MOST: usize = 40;

/// What is dropped on one of the docks.
pub struct Drops {
    state: Rc<RefCell<DropState>>,
    _registered: Option<Registration>,
}

impl Drops {
    /// Lets things be dropped on the dock in this window.
    pub fn on(win: Win) -> Self {
        let state = Rc::<RefCell<DropState>>::default();
        Self {
            _registered: dragdrop::register(win, DROP, state.clone())
                .inspect_err(|e| eprintln!("dropping things on the dock is unavailable: {e}"))
                .ok(),
            state,
        }
    }
}

#[derive(Default)]
pub struct Quick {
    drops: Option<Drops>,
    /// Something held over this app.
    held: Option<usize>,
    /// The folder menu that is open.
    listed: Option<Rc<Listing>>,
}

/// Is it a program (and not a document, folder or link)?
fn is_program(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
}

/// The pin for a file or folder dropped on the dock: of a shortcut to a program, the program.
pub(crate) fn pin_of(path: &Path) -> Pin {
    let stem = path.file_stem().unwrap_or(path.as_os_str());
    let is_link = path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
    let target = is_link
        .then(|| shortcut::read(path).ok())
        .flatten()
        .filter(|s| s.args.is_empty() && is_program(&s.target))
        .map(|s| PathBuf::from(crow_win32::startup::expand_env(&s.target)));
    let what = target.as_deref().unwrap_or(path);
    let name = if path.is_dir() {
        path.file_name().unwrap_or(path.as_os_str())
    } else {
        stem
    };
    Pin {
        path: what.to_string_lossy().into_owned(),
        name: name.to_string_lossy().into_owned(),
    }
}

/// What the open folder menus list.
struct Listing {
    paths: RefCell<Vec<PathBuf>>,
    /// Icons by file type, for those that look the same.
    icons: RefCell<std::collections::HashMap<String, Option<Picture>>>,
    renderer: Renderer,
    most: usize,
}

impl Listing {
    fn picture(&self, path: &Path, is_dir: bool) -> Option<Picture> {
        let ext = path
            .extension()
            .map(|x| x.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let own = matches!(ext.as_str(), "exe" | "lnk" | "url" | "ico" | "appref-ms");
        let key = if is_dir {
            "\\".into()
        } else if own {
            path.to_string_lossy().into_owned()
        } else {
            ext
        };
        if let Some(p) = self.icons.borrow().get(&key) {
            return p.clone();
        }
        let made = files::icon(&path.to_string_lossy(), ICON).and_then(|b| {
            let dpi = 96.0 * b.width as f32 / ICON as f32;
            let pixels = Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            };
            let img = self.renderer.image_from_pixels(&pixels, dpi).ok()?;
            Some(Picture(Rc::new(img)))
        });
        self.icons.borrow_mut().insert(key, made.clone());
        made
    }

    fn add(&self, path: PathBuf) -> usize {
        let mut v = self.paths.borrow_mut();
        v.push(path);
        v.len() - 1
    }

    /// The menu of the folder number `key`.
    fn entries(self: &Rc<Self>, key: usize) -> Vec<Entry> {
        let Some(dir) = self.paths.borrow().get(key).cloned() else {
            return Vec::new();
        };
        let mut v = vec![
            Entry::Item {
                id: ITEM + key,
                glyph: '\u{E838}',
                label: "Open".into(),
                danger: false,
            },
            Entry::Separator,
        ];
        let found = match list(&dir) {
            Ok(f) => f,
            Err(e) => {
                v.push(dim(e.to_string()));
                return v;
            }
        };
        if found.is_empty() {
            v.push(dim("Empty".into()));
        }
        let more = found.len().saturating_sub(self.most);
        for (path, is_dir) in found.into_iter().take(self.most) {
            let picture = self.picture(&path, is_dir);
            let label = label(&path, is_dir);
            let n = self.add(path);
            v.push(if is_dir {
                let me = self.clone();
                Entry::Folder {
                    key: n,
                    fill: Fill(Rc::new(move |k| me.entries(k))),
                    picture,
                    label,
                }
            } else {
                Entry::Rich {
                    id: ITEM + n,
                    glyph: '\u{E8A5}',
                    picture,
                    label,
                    checked: false,
                    enabled: true,
                }
            });
        }
        if more > 0 {
            v.push(Entry::Item {
                id: ITEM + key,
                glyph: '\u{E712}',
                label: format!("{more} more"),
                danger: false,
            });
        }
        v
    }
}

fn dim(label: String) -> Entry {
    Entry::Rich {
        id: 0,
        glyph: ' ',
        picture: None,
        label,
        checked: false,
        enabled: false,
    }
}

/// How something is called in a menu: shortcuts without the end of their name.
fn label(path: &Path, is_dir: bool) -> String {
    let hide = !is_dir
        && path.extension().is_some_and(|x| {
            ["lnk", "url", "appref-ms"]
                .iter()
                .any(|h| x.eq_ignore_ascii_case(h))
        });
    let name = if hide {
        path.file_stem()
    } else {
        path.file_name()
    };
    name.unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// What is in a folder that is not hidden: folders first, by name.
fn list(dir: &Path) -> std::io::Result<Vec<(PathBuf, bool)>> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    let mut v: Vec<(PathBuf, bool)> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
        .filter(|(_, m)| m.file_attributes() & HIDDEN_OR_SYSTEM == 0)
        .map(|(p, m)| (p, m.is_dir()))
        .collect();
    v.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| by_name(&label(&a.0, a.1), &label(&b.0, b.1)))
    });
    Ok(v)
}

/// Names in Explorer's order: "kt" after "Ghost" and before "Windows", "file2" before "file10".
pub(crate) fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    files::natural(&a.to_lowercase(), &b.to_lowercase()).then_with(|| files::natural(a, b))
}

impl App {
    /// Lets things be dropped on the dock.
    pub(crate) fn accept_drops(&mut self, win: Win) {
        self.quick_launch.drops = Some(Drops::on(win));
    }

    pub(crate) fn refuse_drops(&mut self) {
        self.quick_launch.drops = None;
    }

    /// Where things can be dropped on the main dock.
    pub(crate) fn place_drops(&self, win: Win) {
        if let (Some(rect), Some(drops)) = (self.rect, &self.quick_launch.drops) {
            let zones = self.drop_zones(rect, &self.layout(win), self.d(win));
            drops.state.borrow_mut().zones = zones;
        }
    }

    /// And on the one of this number on another display.
    pub(crate) fn place_mirror_drops(&self, i: usize, rect: PxRect, l: &Layout, d: u32) {
        if let Some(drops) = self.mirrors.get(i).map(|m| &m.drops) {
            drops.state.borrow_mut().zones = self.drop_zones(rect, l, d);
        }
    }

    /// On each app, or anywhere else on the bar.
    fn drop_zones(&self, rect: PxRect, l: &Layout, d: u32) -> Vec<Zone> {
        let here = PxRect {
            left: 0,
            top: 0,
            right: rect.width(),
            bottom: rect.height(),
        };
        let mut zones = vec![Zone {
            rect: here,
            folder: PIN.into(),
        }];
        for (i, (app, r)) in self.dock.apps.items.iter().zip(&l.apps).enumerate() {
            if app.path.as_deref().is_some_and(is_program) {
                zones.push(Zone {
                    rect: self.shape.on_screen(here, *r, d),
                    folder: format!("{APP}{i}").into(),
                });
            }
        }
        zones
    }

    /// Something is dragged over the dock, or was dropped on it.
    pub(crate) fn on_drop(&mut self, win: Win) {
        let app_of =
            |folder: &Path| -> Option<usize> { folder.to_str()?.strip_prefix(APP)?.parse().ok() };
        let drops = match self.input_from {
            Some(i) => self.mirrors.get(i).map(|m| &m.drops),
            None => self.quick_launch.drops.as_ref(),
        };
        let Some(drops) = drops else { return };
        let (hover, dropped) = {
            let mut st = drops.state.borrow_mut();
            (st.hover.clone(), core::mem::take(&mut st.dropped))
        };
        let held = hover.as_deref().and_then(app_of);
        if held != self.quick_launch.held {
            self.quick_launch.held = held;
            win.kill_timer(TIMER_HOLD);
            if held.is_some() {
                win.set_timer(TIMER_HOLD, HOLD_MS);
            }
            self.set_hover(win, held.map(Hit::App));
        }
        let mut pinned = false;
        for d in dropped {
            match app_of(&d.folder) {
                Some(i) => {
                    let program = self.dock.apps.items.get(i).and_then(|a| a.path.clone());
                    for p in &d.paths {
                        if let Some(program) = &program
                            && let Err(e) = crate::jump::open_with(program, p)
                        {
                            crate::failed(&p.to_string_lossy(), &e);
                        }
                    }
                }
                None => {
                    for p in &d.paths {
                        pinned |= self.pin(pin_of(p));
                    }
                }
            }
        }
        if pinned {
            pins::save(&self.dock.apps.pins);
            // Not here: this may be handled for a dock on another display.
            win.post(crate::PINS_CHANGED, 0, 0);
        }
    }

    fn pin(&mut self, p: Pin) -> bool {
        let pins = &mut self.dock.apps.pins;
        let new = !pins.iter().any(|o| o.key() == p.key());
        if new {
            pins.push(p);
        }
        new
    }

    /// Something has been held over an app for a while: its window comes forward.
    pub(crate) fn held(&mut self, win: Win) {
        win.kill_timer(TIMER_HOLD);
        let app = self
            .quick_launch
            .held
            .and_then(|i| self.dock.apps.items.get(i));
        if let Some(app) = app
            && let Some(h) = self.dock.apps.by_recency(app).first()
            && !self.dock.is_active(app)
        {
            crate::multitask::bring(*h);
        }
    }

    /// A click on the dock's app `i`: for a pinned folder, its menu. Returns whether it was
    /// one.
    pub(crate) fn open_folder(&mut self, win: Win, i: usize) -> bool {
        let Some(app) = self.dock.apps.items.get(i) else {
            return false;
        };
        let Some(path) = app.path.clone().filter(|_| app.windows.is_empty()) else {
            return false;
        };
        // A folder on a drive that may keep the dock waiting opens in Files.
        if is_program(&path) || !files::is_on_fixed_drive(&path) || !Path::new(&path).is_dir() {
            return false;
        }
        let Some(anchor) = self.layout(win).rect_of(Hit::App(i)) else {
            return false;
        };
        let room = self.mon.map_or(800, |m| m.work.height());
        let room = crow_win32::dpi::to_dips(room, win.dpi());
        let renderer = self.dock.renderer.clone();
        let listing = Rc::new(Listing {
            paths: RefCell::new(vec![PathBuf::from(&path)]),
            icons: Default::default(),
            renderer,
            most: ((room - 120.0) / 34.0).clamp(8.0, MOST as f32) as usize,
        });
        let entries = listing.entries(0);
        self.quick_launch.listed = Some(listing);
        self.open_menu(win, anchor, entries);
        true
    }

    /// Whether a picked item was of a folder's menu, and then opens it.
    pub(crate) fn folder_pick(&mut self, id: usize) -> bool {
        if id < ITEM {
            return false;
        }
        let path = self
            .quick_launch
            .listed
            .as_ref()
            .and_then(|l| l.paths.borrow().get(id - ITEM).cloned());
        if let Some(p) = path
            && let Err(e) = crate::opening::open(&p.to_string_lossy())
        {
            crate::failed(&p.to_string_lossy(), &e);
        }
        true
    }
}

/// The menu of a folder, for design review.
pub fn snapshot(path: &str, dir: &str) -> crow_win32::Result<()> {
    let l = Rc::new(Listing {
        paths: RefCell::new(vec![PathBuf::from(dir)]),
        icons: Default::default(),
        renderer: Renderer::new()?,
        most: 12,
    });
    let entries = l.entries(0);
    crow_ui::menu::snapshot_of(path, entries, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_in_explorers_order() {
        let mut v = [
            "Windows",
            "kt",
            "Ghost Toolbox",
            "colibri-main",
            "file10",
            "File2",
        ];
        v.sort_by(|a, b| by_name(a, b));
        let want = [
            "colibri-main",
            "File2",
            "file10",
            "Ghost Toolbox",
            "kt",
            "Windows",
        ];
        assert_eq!(v, want);
    }

    #[test]
    fn shortcuts_go_without_the_end_of_their_name() {
        assert_eq!(label(Path::new(r"C:\a\Game.lnk"), false), "Game");
        assert_eq!(label(Path::new(r"C:\a\x.txt"), false), "x.txt");
        assert_eq!(label(Path::new(r"C:\a\x.lnk"), true), "x.lnk");
        assert_eq!(label(Path::new(r"C:\"), true), r"C:\");
    }

    #[test]
    fn a_dropped_document_is_pinned_by_its_name() {
        let p = pin_of(Path::new(r"D:\nowhere\Plan 2.docx"));
        assert_eq!(
            (p.path.as_str(), p.name.as_str()),
            (r"D:\nowhere\Plan 2.docx", "Plan 2")
        );
    }
}
