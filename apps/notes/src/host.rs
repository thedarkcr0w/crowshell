//! The one process that has the notes on the screen. Its own window is the notes' button in
//! the taskbar, as Windows 7's was: they are minimized, restored and brought to the front
//! with it. It is never seen itself (it is off the screens), but for its picture where
//! windows are previewed. The program ends with the last note, but for a reminder that is
//! still to come: then it waits for that, with nothing on the screen.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crow_render::{Color, LayeredSurface, Rect};
use crow_ui::menu::{Mailbox, Menu};
use crow_win32::balloon::{self, Answer, Balloon};
use crow_win32::msg::*;
use crow_win32::process::Only;
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
    monitor,
};

use crate::edit::Piece;
use crate::list;
use crate::paper::Pixels;
use crate::place;
use crate::sheet::{Look, Sheet};
use crate::store::{self, Note, Store};
use crate::text::Kit;
use crate::window::{self, Sticker};

/// The window's class. In a check (with a file of its own) another one: it must not find the
/// user's notes, nor be found by what looks for them.
pub fn class() -> &'static str {
    match store::checking() {
        false => "CrowShell.Notes",
        true => "CrowShell.NotesCheck",
    }
}

const NOTE_CLASS: &str = "CrowShell.Note";
const MENU_CLASS: &str = "CrowShell.NotesMenu";

/// From another process: what to do ([`Wish`]).
const WISH: u32 = WM_APP + 1;
/// From a note (`wparam`, its id): another one beside it.
pub const ANOTHER: u32 = WM_APP + 2;
/// It is gone for good.
pub const CLOSED: u32 = WM_APP + 3;
/// It needs another window.
pub const AGAIN: u32 = WM_APP + 4;
/// It got the keyboard.
pub const FOCUSED: u32 = WM_APP + 5;
/// It has another color.
pub const COLORED: u32 = WM_APP + 6;
/// Reminders changed.
pub const ARM: u32 = WM_APP + 7;
/// All notes come to the front.
pub const RAISE: u32 = WM_APP + 8;
/// All notes are put away, until they are asked for again.
pub const END: u32 = WM_APP + 9;
/// The deleted note `wparam` comes back.
pub const RESTORE: u32 = WM_APP + 10;
/// Comes from the notification about a reminder.
const BALLOON: u32 = WM_APP + 11;
const START: u32 = WM_APP + 12;
/// A note gets the keyboard.
const BRING: u32 = WM_APP + 13;

const T_REMIND: usize = 1;

/// How large the picture of the notes is, for previews.
pub const PICTURE: (f32, f32) = (320.0, 220.0);

/// What the program is started for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wish {
    /// All notes, in front; a new one if there are none.
    Open,
    /// The notes that were there when the user signed out.
    SignIn,
    /// A new note, and where its middle goes.
    New(Option<(i32, i32)>),
    /// A note, in front.
    Show(u32),
    /// A deleted note, back.
    Restore(u32),
    /// The gadgets left notes.
    Arrived,
    /// End, and come back at the next start (a new version is installed).
    Quit,
}

impl Wish {
    fn pack(self) -> (usize, isize) {
        match self {
            Wish::Open => (0, 0),
            Wish::SignIn => (1, 0),
            Wish::New(None) => (2, 0),
            Wish::New(Some((x, y))) => {
                (2, 1 << 32 | (x as u16 as isize) << 16 | y as u16 as isize) // 1: there is one
            }
            Wish::Show(id) => (3, id as isize),
            Wish::Restore(id) => (4, id as isize),
            Wish::Arrived => (5, 0),
            Wish::Quit => (6, 0),
        }
    }

    fn unpack(what: usize, v: isize) -> Option<Self> {
        Some(match what {
            0 => Wish::Open,
            1 => Wish::SignIn,
            2 => Wish::New(
                (v >> 32 == 1).then_some(((v >> 16) as u16 as i16 as i32, v as u16 as i16 as i32)),
            ),
            3 => Wish::Show(v as u32),
            4 => Wish::Restore(v as u32),
            5 => Wish::Arrived,
            6 => Wish::Quit,
            _ => return None,
        })
    }
}

/// What the notes share.
pub struct Shared {
    pub kit: Kit,
    pub store: RefCell<Store>,
    pub host: Cell<Option<Win>>,
    /// Where each note is, in pixels.
    pub bodies: RefCell<HashMap<u32, PxRect>>,
    /// What was copied from a note last, with its looks.
    pub clip: RefCell<Option<Piece>>,
    /// A check (`CROWSHELL_TEST_MONITOR=none`): the windows are made, but never shown.
    pub hidden: bool,
    /// `CROWSHELL_DEBUG`: frames are traced to stderr.
    pub trace: bool,
    menu: RefCell<Option<(Window, WindowClass, Mailbox)>>,
}

impl Shared {
    /// The menu's window, made when it is first needed.
    pub fn menu(&self) -> Option<(Win, Mailbox)> {
        let mut m = self.menu.borrow_mut();
        if m.is_none() {
            let made = (|| {
                let class = WindowClass::register(MENU_CLASS)?;
                let mailbox: Mailbox = Default::default();
                let opts = options("Note menu", WindowKind::LayeredPopup);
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

fn options(title: &str, kind: WindowKind) -> WindowOptions {
    WindowOptions {
        title: title.into(),
        kind,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    }
}

struct Host {
    shared: Rc<Shared>,
    class: WindowClass,
    windows: HashMap<u32, Window>,
    wish: Wish,
    /// The note that had the keyboard last.
    last: Option<u32>,
    /// What the window's preview shows.
    picture: Option<LayeredSurface>,
    shown: bool,
    /// A reminder's notification, and the note it is about.
    balloon: Option<(Balloon, u32)>,
}

/// Where a new note goes: beside another one, where nothing is.
fn beside(from: PxRect, size: (i32, i32), work: PxRect, others: &[PxRect]) -> (i32, i32) {
    let (w, h) = size;
    let gap = place::GAP;
    let free = |at: (i32, i32)| {
        let r = place::rect_at(at, size);
        let inside = r.left >= work.left
            && r.right <= work.right
            && r.top >= work.top
            && r.bottom <= work.bottom;
        let apart = |o: &PxRect| {
            r.left >= o.right || o.left >= r.right || r.top >= o.bottom || o.top >= r.bottom
        };
        inside && others.iter().all(apart)
    };
    let sides = [
        (from.right + gap, from.top),
        (from.left - gap - w, from.top),
        (from.left, from.bottom + gap),
        (from.left, from.top - gap - h),
    ];
    if let Some(at) = sides.into_iter().find(|at| free(*at)) {
        return at;
    }
    // Half over it, but on the screen.
    let x = (from.left + 28).min(work.right - w).max(work.left);
    let y = (from.top + 28).min(work.bottom - h).max(work.top);
    (x, y)
}

impl Host {
    fn open(&mut self, win: Win, id: u32, at: Option<(i32, i32)>, focus: bool) {
        let Some(note) = self.shared.store.borrow().get(id).cloned() else {
            return;
        };
        let kind = if note.desktop {
            WindowKind::Gadget { focus: true }
        } else {
            WindowKind::Grouped { by: win.hwnd() }
        };
        let opts = options("Sticky note", kind);
        let sticker = Sticker::new(self.shared.clone(), note, at, focus);
        match Window::create(&self.class, &opts, Box::new(sticker)) {
            Ok(w) => {
                self.windows.insert(id, w);
                if focus {
                    self.last = Some(id);
                }
            }
            Err(e) => eprintln!("note not opened: {e}"),
        }
    }

    fn add(&mut self, win: Win, note: Note, at: Option<(i32, i32)>) {
        let id = self.shared.store.borrow_mut().add(note);
        self.open(win, id, at, true);
        self.changed(win);
        tell_list();
    }

    /// A new note like another one, beside it.
    fn add_beside(&mut self, win: Win, id: u32) {
        let from = self.shared.store.borrow().get(id).cloned();
        let body = self.shared.bodies.borrow().get(&id).copied();
        let mut note = Note::new();
        let mut at = None;
        if let Some(from) = from {
            note.color = from.color;
            note.font = from.font;
            note.text_size = from.text_size;
            note.desktop = from.desktop;
        }
        if let Some(b) = body
            && let Some(m) = monitor::containing((b.left + b.right) / 2, (b.top + b.bottom) / 2)
        {
            let d = self.windows.get(&id).map_or(96, |w| w.win().dpi());
            let size = (dpi::to_px(note.size.0, d), dpi::to_px(note.size.1, d));
            let others: Vec<PxRect> = self.shared.bodies.borrow().values().copied().collect();
            at = Some(beside(b, size, m.work, &others));
        }
        self.add(win, note, at);
    }

    /// Opens the notes that are not there yet.
    fn open_all(&mut self, win: Win) {
        let ids: Vec<u32> = self.shared.store.borrow().all().map(|n| n.id).collect();
        for id in ids {
            if !self.windows.contains_key(&id) {
                self.open(win, id, None, false);
            }
        }
        self.changed(win);
    }

    fn fulfil(&mut self, win: Win, wish: Wish) {
        if wish == Wish::Quit {
            return self.end(win);
        }
        if wish != Wish::SignIn {
            self.shared.store.borrow_mut().set_open(true);
        }
        if wish == Wish::Arrived {
            self.shared.store.borrow_mut().take_arrived();
        }
        if wish != Wish::SignIn || self.shared.store.borrow().open {
            self.open_all(win);
        }
        match wish {
            Wish::Open if self.windows.is_empty() => self.add(win, Note::new(), None),
            Wish::Open => {
                self.unminimize(win);
                win.post(BRING, 0, 0);
            }
            Wish::New(at) => {
                self.unminimize(win);
                let last = self.last.filter(|id| self.windows.contains_key(id));
                match (at, last) {
                    (None, Some(id)) => self.add_beside(win, id),
                    (at, _) => {
                        // Its middle goes there.
                        let (w, h) = (store::SIZE.0 / 2.0, store::SIZE.1 / 2.0);
                        let d = win.dpi();
                        let at = at.map(|(x, y)| (x - dpi::to_px(w, d), y - dpi::to_px(h, d)));
                        self.add(win, Note::new(), at);
                    }
                }
            }
            Wish::Show(id) => {
                self.unminimize(win);
                self.last = Some(id);
                win.post(BRING, 0, 0);
            }
            Wish::Restore(id) => self.restore(win, id),
            Wish::SignIn | Wish::Arrived | Wish::Quit => {}
        }
        self.arm(win);
        self.end_if_done();
    }

    /// Nothing on the screen, and nothing to come.
    fn end_if_done(&self) {
        if self.windows.is_empty() && !self.shared.store.borrow().reminds() {
            post_quit(0);
        }
    }

    fn unminimize(&self, win: Win) {
        if win.hwnd().is_minimized() {
            win.hwnd().restore();
        }
    }

    fn restore(&mut self, win: Win, id: u32) {
        self.unminimize(win);
        if let Some(w) = self.windows.get(&id) {
            w.win().post(window::BACK, 0, 0);
        } else if self.shared.store.borrow_mut().dig(id) {
            self.open(win, id, None, true);
            self.changed(win);
            tell_list();
        }
    }

    /// The note that comes to the front with the keyboard: the last one, or the one that was
    /// written on last.
    fn first(&self) -> Option<u32> {
        if let Some(id) = self.last.filter(|id| self.windows.contains_key(id)) {
            return Some(id);
        }
        let store = self.shared.store.borrow();
        store
            .all()
            .filter(|n| self.windows.contains_key(&n.id))
            .max_by_key(|n| (!n.desktop, n.changed))
            .map(|n| n.id)
    }

    fn bring(&mut self) {
        let first = self.first();
        for (id, w) in &self.windows {
            if Some(*id) != first {
                w.win().post(window::FRONT, 0, 0);
            }
        }
        if let Some(w) = first.and_then(|id| self.windows.get(&id)) {
            w.win().post(window::FRONT, 1, 0);
        }
    }

    /// Notes came or went: the button in the taskbar, and its picture.
    fn changed(&mut self, win: Win) {
        let store = self.shared.store.borrow();
        let any = store
            .all()
            .any(|n| !n.desktop && self.windows.contains_key(&n.id));
        drop(store);
        if any != self.shown {
            self.shown = any;
            self.paint(win);
            win.set_visible(any && !self.shared.hidden);
        } else if any {
            self.paint(win);
        }
    }

    /// Off all displays.
    fn spot(win: Win) -> PxRect {
        let d = win.dpi();
        let size = (dpi::to_px(PICTURE.0, d), dpi::to_px(PICTURE.1, d));
        let all = monitor::all();
        let left = all.iter().map(|(m, _)| m.monitor.left).min().unwrap_or(0);
        let top = all.iter().map(|(m, _)| m.monitor.top).min().unwrap_or(0);
        place::rect_at((left - 2 * size.0, top), size)
    }

    /// Draws the picture that previews of the window show: a few of the notes.
    fn paint(&mut self, win: Win) {
        if win.hwnd().is_minimized() {
            return;
        }
        let sheets: Vec<Sheet> = {
            let store = self.shared.store.borrow();
            let mut v: Vec<&Note> = store.all().filter(|n| !n.desktop).collect();
            v.sort_by_key(|n| std::cmp::Reverse(n.changed));
            v.iter()
                .take(3)
                .map(|n| Sheet::new(&self.shared.kit, (*n).clone()))
                .collect()
        };
        let mut s = self
            .picture
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let kit = &self.shared.kit;
        let d = win.dpi();
        let r = s.draw(&kit.r, Self::spot(win), d, |c| {
            picture(c, kit, &sheets, Pixels(d as f32 / 96.0));
        });
        if let Err(e) = r {
            eprintln!("notes' picture not drawn: {e}");
        }
    }

    fn closed(&mut self, win: Win, id: u32) {
        self.windows.remove(&id);
        self.changed(win);
        self.end_if_done();
    }

    /// All notes are put away, until they are asked for again (or one has to remind).
    fn put_away(&mut self, win: Win) {
        self.shared.store.borrow_mut().set_open(false);
        // Saved when its window goes.
        self.windows.clear();
        self.last = None;
        self.changed(win);
        self.end_if_done();
    }

    /// Ends the program; the notes are saved when their windows go.
    fn end(&mut self, _win: Win) {
        self.balloon = None;
        post_quit(0);
    }

    // --- Reminders --------------------------------------------------------------------------

    /// Waits for the next reminder.
    fn arm(&mut self, win: Win) {
        win.kill_timer(T_REMIND);
        let now = store::now();
        let store = self.shared.store.borrow();
        let next = store.all().filter_map(|n| n.remind).min();
        if let Some(t) = next {
            // At most a day: timers know no longer ones.
            let ms = (t.saturating_sub(now) * 1000).clamp(200, 24 * 3600 * 1000);
            win.set_timer(T_REMIND, ms as u32);
        }
    }

    fn remind(&mut self, win: Win) {
        let due = self.shared.store.borrow_mut().take_due(store::now());
        for id in &due {
            if !self.windows.contains_key(id) {
                self.open(win, *id, None, false);
                self.changed(win);
            }
            if let Some(w) = self.windows.get(id) {
                w.win().post(window::RING, 0, 0);
            }
            let title = self.shared.store.borrow().get(*id).map(Note::title);
            if let Some(title) = title.filter(|_| !self.shared.hidden) {
                self.balloon = None; // one at a time
                self.balloon = Balloon::show(win, BALLOON, "Sticky Notes", &title)
                    .inspect_err(|e| eprintln!("no notification: {e}"))
                    .ok()
                    .map(|b| (b, *id));
            }
        }
        if !due.is_empty() && win.hwnd().is_minimized() {
            win.hwnd().restore_behind();
        }
        self.arm(win);
    }
}

/// A few notes over each other.
pub fn picture(c: &mut crow_render::Canvas<'_>, kit: &Kit, sheets: &[Sheet], px: Pixels) {
    let (w, h) = c.size();
    let n = sheets.len();
    for (i, s) in sheets.iter().enumerate().rev() {
        let (sw, sh) = s.size();
        let k = (150.0 / sw).min(150.0 / sh).min(0.8);
        // The newest in front, in the middle.
        let dx = [0.0, -66.0, 66.0][i];
        let dx = if n == 2 { dx + 33.0 } else { dx };
        let x = (w - sw * k) / 2.0 + dx;
        let y = (h - sh * k) / 2.0 + if i == 0 { 6.0 } else { -8.0 };
        c.set_origin(x, y);
        c.scaled((0.0, 0.0), (k, k), |c| {
            s.draw(c, kit, Look::default(), Pixels(px.0 * k));
        });
        c.set_origin(0.0, 0.0);
    }
    if n == 0 {
        c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::TRANSPARENT);
    }
}

impl WindowHandler for Host {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let id = m.wparam as u32;
        match m.id {
            WM_CREATE => {
                self.shared.host.set(Some(win));
                win.post(START, 0, 0);
            }
            START => {
                let wish = self.wish;
                self.fulfil(win, wish);
            }
            WISH => {
                if let Some(wish) = Wish::unpack(m.wparam, m.lparam) {
                    self.fulfil(win, wish);
                }
            }
            ANOTHER => self.add_beside(win, id),
            CLOSED => self.closed(win, id),
            AGAIN => {
                self.windows.remove(&id);
                self.open(win, id, None, true);
                self.changed(win);
            }
            FOCUSED => self.last = Some(id),
            COLORED => self.changed(win),
            ARM => self.arm(win),
            RAISE | BRING => self.bring(),
            END => self.put_away(win),
            RESTORE => self.restore(win, id),
            BALLOON => {
                if let Some(a) = balloon::answer(m.lparam)
                    && let Some((_, id)) = self.balloon.take()
                    && a == Answer::Clicked
                {
                    self.fulfil(win, Wish::Show(id));
                }
            }
            WM_TIMER if m.wparam == T_REMIND => self.remind(win),
            // The clock was set, or the PC was asleep.
            WM_TIMECHANGE => self.arm(win),
            WM_POWERBROADCAST => {
                if m.wparam == PBT_APMRESUMEAUTOMATIC as usize {
                    self.arm(win);
                }
                return None;
            }
            WM_ACTIVATE => {
                // The button in the taskbar: to the note that had the keyboard.
                let (how, minimized) = (m.wparam & 0xFFFF, m.wparam >> 16);
                if how as u32 != WA_INACTIVE && minimized == 0 {
                    win.post(BRING, 0, 0);
                }
                return None;
            }
            // It is moved by nobody but us.
            WM_WINDOWPOSCHANGED => {
                let h = win.hwnd();
                let spot = Self::spot(win);
                if self.shown && !h.is_minimized() && h.rect().is_some_and(|r| r != spot) {
                    win.set_rect_px(spot.left, spot.top, spot.right, spot.bottom);
                }
                return None;
            }
            WM_DISPLAYCHANGE => self.changed(win),
            WM_PAINT => win.paint(|| ()),
            WM_ERASEBKGND => return Some(1),
            // "Close" at the button in the taskbar.
            WM_CLOSE => self.put_away(win),
            WM_DESTROY => {
                self.shared.host.set(None);
                self.picture = None;
                self.windows.clear();
                post_quit(0);
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Does what is wished for; in the process that has the notes on the screen, if there is one.
pub fn run(wish: Wish) -> crow_win32::Result<()> {
    if tell(wish) || wish == Wish::Quit {
        return Ok(());
    }
    let Some(_only) = Only::one(&format!("Local\\{}", class()), 3000) else {
        tell(wish);
        return Ok(());
    };
    let mut store = match Store::load() {
        Ok(s) => s,
        Err(e) => {
            // Better none than to write over them.
            eprintln!("the notes cannot be read: {e}");
            return Ok(());
        }
    };
    let came = store.take_arrived();
    if came > 0 {
        store.set_open(true);
    }
    let none = !store.open || store.all().next().is_none();
    if wish == Wish::SignIn && came == 0 && none && !store.reminds() {
        return Ok(());
    }
    if let Err(e) = monitor::test_area() {
        eprintln!("{e}");
        return Ok(());
    }
    crow_ui::glass::load();
    let class = WindowClass::register(class())?;
    let host = Host {
        shared: Rc::new(Shared {
            kit: Kit::new()?,
            store: RefCell::new(store),
            host: Cell::new(None),
            bodies: Default::default(),
            clip: RefCell::new(None),
            hidden: std::env::var("CROWSHELL_TEST_MONITOR").is_ok_and(|v| v == "none"),
            trace: std::env::var_os("CROWSHELL_DEBUG").is_some(),
            menu: RefCell::new(None),
        }),
        class: WindowClass::register_with(NOTE_CLASS, true)?,
        windows: HashMap::new(),
        wish,
        last: None,
        picture: None,
        shown: false,
        balloon: None,
    };
    let opts = options("Sticky Notes", WindowKind::Group);
    let window = Window::create(&class, &opts, Box::new(host))?;
    run_message_loop();
    drop(window);
    Ok(())
}

/// Whether another process has the notes; it does what is wished for.
fn tell(wish: Wish) -> bool {
    let Some(h) = Hwnd::find_by_class(class()) else {
        return false;
    };
    h.allow_foreground(); // a note takes the keyboard
    let (w, l) = wish.pack();
    h.post(WISH, w, l);
    true
}

/// Tells the list of notes that there is something new.
pub fn tell_list() {
    if let Some(h) = Hwnd::find_by_class(list::class()) {
        h.post(list::CHANGED, 0, 0);
    }
}

/// Opens the list of notes.
pub fn open_list() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), "--list") {
        eprintln!("list not opened: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wishes_travel_in_messages() {
        for wish in [
            Wish::Open,
            Wish::SignIn,
            Wish::New(None),
            Wish::New(Some((0, 0))),
            Wish::New(Some((-1200, 30))),
            Wish::Show(7),
            Wish::Restore(u32::MAX),
            Wish::Arrived,
            Wish::Quit,
        ] {
            let (w, l) = wish.pack();
            assert_eq!(Wish::unpack(w, l), Some(wish));
        }
        assert_eq!(Wish::unpack(99, 0), None);
    }

    #[test]
    fn new_notes_go_beside() {
        let work = place::rect_at((0, 0), (1000, 800));
        let size = (200, 200);
        let a = place::rect_at((300, 100), size);
        let g = place::GAP;
        let at = beside(a, size, work, &[a]);
        assert_eq!(at, (500 + g, 100));
        let b = place::rect_at(at, size);
        // Taken: on the other side.
        assert_eq!(beside(a, size, work, &[a, b]), (100 - g, 100));
        // No room at all: over it, but on the screen.
        let all = [work];
        let c = place::rect_at((790, 590), size);
        assert_eq!(beside(c, size, work, &all), (800, 600));
    }
}
