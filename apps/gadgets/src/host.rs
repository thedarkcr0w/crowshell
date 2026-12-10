//! The one process that hosts every gadget: a hidden window that opens and closes them, and
//! what they share. It ends when there are none.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use crow_ui::menu::{Mailbox, Menu};
use crow_win32::msg::*;
use crow_win32::power::{DisplayWatch, display_on};
use crow_win32::process::Only;
use crow_win32::session::{self, LockWatch};
use crow_win32::winevent::{self, WinEventHook};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions,
};

use crate::designs;
use crate::frame::{self, Frame};
use crate::gadget::{Kind, Kit};
use crate::layout::{Bar, Guides};
use crate::live::{self, Live};
use crate::place::{self, Edge, Place};
use crate::store::{Item, Store};

/// The host's window class. In a check (with a file of its own) another one: it must not
/// find the user's gadgets.
fn class() -> &'static str {
    match std::env::var_os("CROWSHELL_GADGETS_FILE") {
        None => "CrowShell.Gadgets",
        Some(_) => "CrowShell.GadgetsCheck",
    }
}

const GADGET_CLASS: &str = "CrowShell.Gadget";
const MENU_CLASS: &str = "CrowShell.GadgetMenu";

const START: u32 = WM_APP + 1;
/// Add a gadget: `wparam` is its design (in [`designs::all`]), `lparam` where ([`pack`]).
pub const ADD: u32 = WM_APP + 2;
/// Take a gadget (`wparam`, its id) off the desktop.
pub const CLOSE: u32 = WM_APP + 3;
/// Open another one like the gadget `wparam` beside it.
pub const ANOTHER: u32 = WM_APP + 4;
/// Gadgets paused or went on.
pub const PAUSED: u32 = WM_APP + 5;
/// Bring every gadget in front of the windows, until another window comes to the front
/// (Windows 7's Win+G); once more puts them back.
const FRONT: u32 = WM_APP + 7;
const EVENTS: u32 = WM_APP + 6;
/// What the gadgets show of the PC is there.
pub const LIVE: u32 = WM_APP + 8;
/// Add the sidebar: `lparam` is where ([`pack`]), or nowhere in particular.
const SIDEBAR: u32 = WM_APP + 10;
/// Gadgets that let clicks through don't (`wparam` 1), or do again: the gallery is open, where
/// one may want to change that.
const TOUCH: u32 = WM_APP + 11;
/// A gadget wants to know of the PC, or may be seen again.
pub const LIVE_LOOK: u32 = WM_APP + 9;
/// Edit the layout, and stop it.
pub const EDIT: u32 = WM_APP + 12;
pub const EDIT_END: u32 = WM_APP + 13;
/// Show other gadgets ([`crate::themes::swap`]); `wparam` 1: keep those there are.
const LOAD: u32 = WM_APP + 14;
/// The wallpapers were looked at.
const BEHIND: u32 = WM_APP + 15;

/// A point of the screens in a message.
fn pack(at: Option<(i32, i32)>) -> isize {
    match at {
        None => 0,
        Some((x, y)) => {
            1 << 32 | (x as u16 as isize) << 16 | y as u16 as isize // 1: there is one
        }
    }
}

fn unpack(v: isize) -> Option<(i32, i32)> {
    (v >> 32 == 1).then_some(((v >> 16) as u16 as i16 as i32, v as u16 as i16 as i32))
}

/// What the gadgets share.
pub struct Shared {
    pub kit: Kit,
    pub store: RefCell<Store>,
    pub host: Cell<Option<Win>>,
    /// Where each gadget is, in pixels.
    pub bodies: RefCell<HashMap<u32, PxRect>>,
    /// Gadgets that wait until they can be seen again.
    pub paused: RefCell<BTreeSet<u32>>,
    pub display_on: Cell<bool>,
    /// What they show of the PC.
    pub live: Live,
    /// A check (`CROWSHELL_TEST_MONITOR=none`): the windows are made, but never shown.
    pub hidden: bool,
    /// `CROWSHELL_DEBUG`: frames are traced to stderr.
    pub trace: bool,
    /// The layout is being edited.
    pub editing: Cell<bool>,
    pub guides: RefCell<Guides>,
    menu: RefCell<Option<(Window, WindowClass, Mailbox)>>,
}

impl Shared {
    fn new(store: Store) -> crow_win32::Result<Self> {
        Ok(Self {
            kit: Kit::new()?,
            store: RefCell::new(store),
            host: Cell::new(None),
            bodies: Default::default(),
            paused: Default::default(),
            display_on: Cell::new(true),
            live: Live::default(),
            hidden: std::env::var("CROWSHELL_TEST_MONITOR").is_ok_and(|v| v == "none"),
            trace: std::env::var_os("CROWSHELL_DEBUG").is_some(),
            editing: Cell::new(false),
            guides: Default::default(),
            menu: RefCell::new(None),
        })
    }

    /// Gadgets stay where they are.
    pub fn locked(&self) -> bool {
        self.store.borrow().desktop.is_on("lock", false)
    }

    /// The grid gadgets keep to while the layout is edited, in pixels; 0: none.
    pub fn grid(&self) -> i32 {
        let n = self.store.borrow().desktop.number("grid");
        n.map_or(crate::layout::GRID, |n| n as i32)
    }

    /// Changes a setting that goes for all gadgets.
    pub fn set_desktop(&self, key: &str, value: &str) {
        let mut s = self.store.borrow_mut();
        s.desktop.set(key, value);
        s.save();
    }

    /// The menu's window, made when it is first needed.
    pub fn menu(&self) -> Option<(Win, Mailbox)> {
        let mut m = self.menu.borrow_mut();
        if m.is_none() {
            let made = (|| {
                let class = WindowClass::register(MENU_CLASS)?;
                let mailbox: Mailbox = Default::default();
                let opts = window_options("Gadget menu", WindowKind::LayeredPopup);
                let menu = Box::new(Menu::new(mailbox.clone())?);
                Ok::<_, crow_win32::Error>((Window::create(&class, &opts, menu)?, class, mailbox))
            })();
            *m = made
                .inspect_err(|e| eprintln!("menu unavailable: {e}"))
                .ok();
        }
        m.as_ref().map(|(w, _, b)| (w.win(), b.clone()))
    }
}

fn window_options(title: &str, kind: WindowKind) -> WindowOptions {
    WindowOptions {
        title: title.into(),
        kind,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    }
}

/// How a gadget comes to the desktop.
#[derive(Clone, Copy, Default)]
struct Arrival {
    /// Where its middle goes.
    at: Option<(i32, i32)>,
    /// The user just asked for it.
    asked: bool,
}

/// A gadget to add: its design, and where its middle goes.
pub type Added = (usize, Option<(i32, i32)>);

struct Host {
    shared: Rc<Shared>,
    class: WindowClass,
    windows: HashMap<u32, Window>,
    /// What to add first.
    first: Option<Added>,
    /// The bar that says that the layout is edited.
    bar: Option<(Window, WindowClass)>,
    /// And the sidebar.
    sidebar: bool,
    _display: Option<DisplayWatch>,
    _lock: Option<LockWatch>,
    /// Windows coming to the front, closing or moving may uncover a paused gadget.
    hooks: Vec<WinEventHook>,
    /// The gadgets are in front of the windows.
    front: bool,
}

impl Host {
    fn open(&mut self, id: u32, arrival: Arrival) {
        let Some(item) = self.shared.store.borrow().get(id).cloned() else {
            return;
        };
        let kind = item.kind;
        let note = kind == Kind::Note;
        let opts = window_options(kind.name(), WindowKind::Gadget { focus: note });
        let frame = Frame::new(
            id,
            self.shared.clone(),
            item,
            arrival.at,
            note && arrival.asked,
        );
        match Window::create(&self.class, &opts, Box::new(frame)) {
            Ok(w) => {
                self.windows.insert(id, w);
            }
            Err(e) => eprintln!("{} not opened: {e}", kind.name()),
        }
    }

    /// Adds a gadget of the gallery's.
    fn add_design(&mut self, design: usize, at: Option<(i32, i32)>) {
        let Some(d) = designs::all().get(design) else {
            return;
        };
        let mut item = d.item();
        if let (Kind::Visual, "edge", None) = (d.kind, d.design, at)
            && let Some(s) = place::screens().first()
        {
            item.place = Some(Place::at(s, (Edge::Middle, 0), (Edge::Far, 0)));
        }
        self.add(item, at);
    }

    /// Looks at the wallpaper, when a gadget wants to know how bright it is.
    fn look_behind(&self, win: Win) {
        let wants = self.shared.store.borrow().items.iter().any(|(_, i)| {
            use Kind::*;
            matches!(i.kind, Time | Month | Song | Words | Strip | Visual)
        });
        if wants && !self.shared.hidden {
            crate::behind::look(win, BEHIND);
        }
    }

    fn set_editing(&mut self, on: bool) {
        if self.shared.editing.replace(on) == on {
            return;
        }
        self.front = false;
        self.bar = if on {
            Bar::open(self.shared.clone())
                .inspect_err(|e| eprintln!("edit bar: {e}"))
                .ok()
        } else {
            self.shared.guides.borrow_mut().hide();
            None
        };
        for w in self.windows.values() {
            w.win().post(frame::EDITING, usize::from(on), 0);
        }
    }

    /// Adds the sidebar, at the edge of a display that is nearest to a point.
    fn add_sidebar(&mut self, at: Option<(i32, i32)>) {
        let screens = place::screens();
        let screen = match at {
            Some((x, y)) => place::screen_at(&screens, x, y),
            None => screens.first(),
        };
        let Some(screen) = screen else { return };
        let middle = (screen.whole.left + screen.whole.right) / 2;
        let left = at.is_some_and(|(x, _)| x < middle);
        for (kind, opts, size) in crate::sidebar::items() {
            let mut item = Item::new(kind);
            (item.opts, item.size) = (opts, size);
            let id = self.shared.store.borrow_mut().add(item.clone());
            let mut frame = Frame::new(id, self.shared.clone(), item, None, false);
            frame.column = Some((screen.clone(), left));
            let opts = window_options(kind.name(), WindowKind::Gadget { focus: false });
            match Window::create(&self.class, &opts, Box::new(frame)) {
                Ok(w) => {
                    self.windows.insert(id, w);
                }
                Err(e) => eprintln!("{} not opened: {e}", kind.name()),
            }
        }
    }

    fn add(&mut self, item: Item, at: Option<(i32, i32)>) {
        let id = self.shared.store.borrow_mut().add(item);
        self.open(id, Arrival { at, asked: true });
    }

    fn start(&mut self) {
        let ids: Vec<u32> = {
            let s = self.shared.store.borrow();
            s.items.iter().map(|(id, _)| *id).collect()
        };
        for id in ids {
            self.open(id, Arrival::default());
        }
        if let Some((design, at)) = self.first.take() {
            self.add_design(design, at);
        }
        if self.sidebar {
            self.add_sidebar(None);
        }
    }

    fn wake(&self, only_paused: bool) {
        self.shared.live.look_again(&self.shared);
        let paused = self.shared.paused.borrow();
        for (id, w) in &self.windows {
            if !only_paused || paused.contains(id) {
                w.win().post(frame::WAKE, 0, 0);
            }
        }
    }

    fn set_front(&mut self, win: Win, on: bool) {
        self.front = on;
        for w in self.windows.values() {
            w.win().post(frame::RAISE, usize::from(on), 0);
        }
        self.set_hooks(win);
    }

    /// Listens for windows that move away from gadgets, while one waits for that.
    fn set_hooks(&mut self, win: Win) {
        let wanted = self.front || !self.shared.paused.borrow().is_empty();
        if wanted && self.hooks.is_empty() {
            use winevent::*;
            set_notify(win, EVENTS);
            for (from, to) in [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART),
            ] {
                match WinEventHook::install(from, to) {
                    Ok(h) => self.hooks.push(h),
                    Err(e) => eprintln!("window events unavailable: {e}"),
                }
            }
        } else if !wanted {
            self.hooks.clear();
        }
    }
}

impl WindowHandler for Host {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                self.shared.host.set(Some(win));
                self._display = DisplayWatch::start(win)
                    .inspect_err(|e| eprintln!("display state unknown: {e}"))
                    .ok();
                self._lock = LockWatch::start(win)
                    .inspect_err(|e| eprintln!("locking unknown: {e}"))
                    .ok();
                win.post(START, 0, 0);
            }
            WM_TIMER if m.wparam == live::TIMER => self.shared.live.tick(&self.shared, win),
            LIVE => self.shared.live.answered(win),
            LIVE_LOOK => self.shared.live.tick(&self.shared, win),
            _ if let Some(locked) = session::locked(&m) => {
                self.shared.live.locked.set(locked);
                self.shared.live.look_again(&self.shared);
                // Those that move stop, or go on.
                self.wake(false);
            }
            START => {
                self.start();
                self.look_behind(win);
            }
            ADD => {
                self.add_design(m.wparam, unpack(m.lparam));
                self.look_behind(win);
            }
            BEHIND => {
                crate::behind::take();
                for w in self.windows.values() {
                    w.win().post(frame::DRAW, 0, 0);
                }
            }
            // `SPI_SETDESKWALLPAPER`.
            WM_SETTINGCHANGE if m.wparam == 0x14 => {
                self.look_behind(win);
                return None;
            }
            LOAD => {
                let swapped = {
                    let mut s = self.shared.store.borrow_mut();
                    crate::themes::swap(&mut s, m.wparam != 0)
                };
                if swapped {
                    self.set_editing(false);
                    self.windows.clear();
                    self.start();
                    self.look_behind(win);
                    self.set_hooks(win);
                    if self.windows.is_empty() {
                        post_quit(0);
                    }
                }
            }
            EDIT => self.set_editing(true),
            EDIT_END => self.set_editing(false),
            TOUCH => {
                for w in self.windows.values() {
                    w.win().post(frame::TOUCH, m.wparam, 0);
                }
            }
            SIDEBAR => self.add_sidebar(unpack(m.lparam)),
            CLOSE => {
                let id = m.wparam as u32;
                self.windows.remove(&id);
                self.shared.store.borrow_mut().remove(id);
                self.set_hooks(win);
                if self.windows.is_empty() {
                    post_quit(0);
                }
            }
            ANOTHER => {
                let id = m.wparam as u32;
                let from = self.shared.store.borrow().get(id).cloned();
                let body = self.shared.bodies.borrow().get(&id).copied();
                if let (Some(from), Some(b)) = (from, body) {
                    let mut item = Item::new(from.kind);
                    // The same paper, with nothing on it.
                    for key in ["color", "hand"] {
                        if let Some(v) = from.opts.get(key) {
                            item.opts.set(key, v);
                        }
                    }
                    let at = ((b.left + b.right) / 2 + 28, (b.top + b.bottom) / 2 + 28);
                    self.add(item, Some(at));
                }
            }
            PAUSED => self.set_hooks(win),
            FRONT => self.set_front(win, !self.front),
            EVENTS => {
                let (events, _) = winevent::drain();
                let came = events
                    .iter()
                    .any(|e| e.event == winevent::EVENT_SYSTEM_FOREGROUND);
                if self.front && came {
                    self.set_front(win, false);
                }
                self.wake(true);
            }
            WM_POWERBROADCAST => {
                if let Some(on) = display_on(&m)
                    && self.shared.display_on.replace(on) != on
                    && on
                {
                    self.wake(false);
                }
                return None;
            }
            WM_PAINT => win.paint(|| ()),
            WM_DESTROY => {
                self.shared.host.set(None);
                self.bar = None;
                self.windows.clear();
                post_quit(0);
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Shows the gadgets, and one more if asked; a process that already does is told instead.
pub fn run(add: Option<Added>, load: Option<bool>) -> crow_win32::Result<()> {
    run_with(add, load, false)
}

/// [`run`], and adds the sidebar.
pub fn run_sidebar() -> crow_win32::Result<()> {
    run_with(None, None, true)
}

fn run_with(add: Option<Added>, load: Option<bool>, sidebar: bool) -> crow_win32::Result<()> {
    if tell(add) {
        if let Some(h) = Hwnd::find_by_class(class()) {
            if let Some(keep) = load {
                h.post(LOAD, usize::from(keep), 0);
            }
            if sidebar {
                h.post(SIDEBAR, 0, pack(None));
            }
        }
        return Ok(());
    }
    let Some(_only) = Only::one(&format!("Local\\{}", class()), 3000) else {
        tell(add);
        return Ok(());
    };
    let mut store = Store::load();
    if let Some(keep) = load {
        crate::themes::swap(&mut store, keep);
    }
    if store.items.is_empty() && add.is_none() && !sidebar {
        return Ok(());
    }
    if let Err(e) = crow_win32::monitor::test_area() {
        eprintln!("{e}");
        return Ok(());
    }
    crow_ui::glass::load();
    let class = WindowClass::register(class())?;
    let host = Host {
        shared: Rc::new(Shared::new(store)?),
        class: WindowClass::register_with(GADGET_CLASS, true)?,
        windows: HashMap::new(),
        first: add,
        bar: None,
        sidebar,
        _display: None,
        _lock: None,
        hooks: Vec::new(),
        front: false,
    };
    // Never shown.
    let opts = window_options("Gadgets", WindowKind::Dock);
    let window = Window::create(&class, &opts, Box::new(host))?;
    run_message_loop();
    drop(window);
    Ok(())
}

/// Whether another process hosts the gadgets; it adds the one asked for.
fn tell(add: Option<Added>) -> bool {
    let Some(h) = Hwnd::find_by_class(class()) else {
        return false;
    };
    if let Some((design, at)) = add {
        h.allow_foreground(); // a new note takes the keyboard
        h.post(ADD, design, pack(at));
    }
    true
}

/// Has the arrangement that was made ready take the desktop ([`crate::themes::apply`]).
pub fn load(keep_before: bool) {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.post(LOAD, usize::from(keep_before), 0);
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let arg = if keep_before { "--load" } else { "--load-back" };
    if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), arg) {
        eprintln!("theme not shown: {e}");
    }
}

/// Edits the layout.
pub fn edit() {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.allow_foreground();
        h.post(EDIT, 0, 0);
    }
}

/// Adds a gadget to the desktop, starting the process that hosts them if it is not there.
pub fn add(design: usize, at: Option<(i32, i32)>) {
    if tell(Some((design, at))) {
        return;
    }
    let Some(d) = designs::all().get(design) else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut args = format!("--add {}", d.key());
    if let Some((x, y)) = at {
        args.push_str(&format!(" {x} {y}"));
    }
    if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), &args) {
        eprintln!("{} not added: {e}", d.name());
    }
}

/// Adds the sidebar, at the edge nearest to a point.
pub fn add_sidebar(at: Option<(i32, i32)>) {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.post(SIDEBAR, 0, pack(at));
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let args = format!("--add {}", crate::sidebar::KEY);
    if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), &args) {
        eprintln!("the sidebar not added: {e}");
    }
}

/// Has every gadget take clicks, or only those that otherwise do.
pub fn touch(on: bool) {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.post(TOUCH, usize::from(on), 0);
    }
}

/// Brings the gadgets in front of the windows, or puts them back.
pub fn front() {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.post(FRONT, 0, 0);
    }
}

/// Closes the gadgets (they come back at the next start).
pub fn quit() {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.post(WM_CLOSE, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_travel_in_messages() {
        for at in [None, Some((0, 0)), Some((-1200, 30)), Some((5119, -40))] {
            assert_eq!(unpack(pack(at)), at);
        }
    }
}
