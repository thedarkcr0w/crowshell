//! CrowShell Manage: Windows' management consoles in one window (docs/roadmap-legacy.md).
//!
//! - **Devices** (Device Manager): the devices by class, what is wrong with those that have a
//!   problem, the driver, turning off and on, uninstalling, scanning for new ones.
//! - **Events** (Event Viewer, Reliability Monitor): what went wrong in the last two weeks,
//!   day by day, and the logs by level, time, source and text.
//! - **Scheduled tasks** (Task Scheduler): when each runs and how that went, in words;
//!   running, ending, turning off and deleting them.
//! - **Disks** (Disk Management): partitions drawn to scale, how the disks are doing, names
//!   and drive letters. Formatting and partitioning stay with Windows.
//! - **Environment** (System Properties' environment variables): yours and the PC's, with
//!   Path as a list.
//! - **Registry** (Registry Editor): keys, values, an address bar, searching, exporting; a
//!   key that is deleted is exported first.
//!
//! Every tool reads on worker threads, when it is opened and not before. Whatever changes
//! something asks for a second click; whatever needs administrator rights says so, and the
//! footer offers to open Manage again with them (Windows asks).
//!
//! ```text
//! crowshell-manage [tool]                     # devices, events, tasks, disks, ...
//! crowshell-manage --snapshot out.png [tool]  # draw it into a picture, without a window
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod devices;
mod disk_forms;
mod disks;
mod environment;
mod events;
mod kit;
mod registry;
mod schedule;

use std::process::ExitCode;

use crow_render::{Backend, Canvas, Color, Frame, Rect, Renderer, Surface};
use crow_theme::window::{BASE_OPAQUE, CARD, CARD_HOVER, SIDEBAR_TINT};
use crow_theme::{ACCENT, MUTED, RED, TEXT};
use crow_ui::{doing, menu, stops, table};
use crow_win32::dwm;
use crow_win32::msg::{self, *};
use crow_win32::{
    Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, console, dpi,
};
use kit::{Cx, Id, Kind, Note, Styles, Ui};

const CLASS: &str = "CrowShell.Manage";
const CHECK_CLASS: &str = "CrowShell.Check.Manage";
const MENU_CLASS: &str = "CrowShell.Manage.Menu";
/// The registered message an open window takes to switch to a tool (`wparam`).
const SHOW_TOOL: &str = "CrowShell.Manage.ShowTool";
/// Where what went wrong after the window was closed is kept for the next one.
const WORD: &str = "manage";
/// Windows' word that devices came or went.
const WM_DEVICECHANGE: u32 = 0x0219;
const DBT_DEVNODES_CHANGED: usize = 7;

/// The window is no smaller.
const LEAST: (f32, f32) = (1036.0, 520.0);
const VK_SPACE: u16 = 0x20;
const SIDEBAR_W: f32 = 220.0;
const PAD: f32 = 28.0;
const NAV_ROW: f32 = 38.0;
const NAV_Y: f32 = 52.0;
const PAGE_Y: f32 = 92.0;
const FOOT_H: f32 = 44.0;
const SIZE: (f32, f32) = (1280.0, 800.0);

/// Clicks that wait for another one are forgotten.
const TIMER_DISARM: usize = 1;
/// Devices came or went; read them again when that has settled.
const TIMER_DEVICES: usize = 2;

/// Glyph, title, other names for the command line.
const TOOLS: [(char, &str, &[&str]); 6] = [
    (
        '\u{E950}',
        "Devices",
        &["devmgmt", "devmgmt.msc", "device-manager"],
    ),
    (
        '\u{E9D9}',
        "Events",
        &["eventvwr", "eventvwr.msc", "event-viewer", "reliability"],
    ),
    (
        '\u{E823}',
        "Scheduled tasks",
        &["tasks", "taskschd", "taskschd.msc", "task-scheduler"],
    ),
    (
        '\u{EDA2}',
        "Disks",
        &["diskmgmt", "diskmgmt.msc", "disk-management"],
    ),
    (
        '\u{E943}',
        "Environment",
        &["variables", "environment-variables", "path"],
    ),
    ('\u{E74C}', "Registry", &["regedit", "registry-editor"]),
];
const DEVICES: usize = 0;
const EVENTS: usize = 1;
const SCHEDULE: usize = 2;
const DISKS: usize = 3;
const ENVIRONMENT: usize = 4;
const REGISTRY: usize = 5;

/// Where a tool draws.
#[derive(Clone, Copy)]
pub struct Page {
    /// Right of the title: buttons and the search field.
    pub bar: Rect,
    pub body: Rect,
}

/// One of the tools. Keys and characters a tool does not want fall through to the window.
pub trait Tool {
    /// The tool was opened, or F5 was pressed: read what it shows (again).
    fn refresh(&mut self, win: Option<Win>);
    /// A worker may be done.
    fn poll(&mut self, win: Option<Win>);
    /// Something is still being read.
    fn busy(&self) -> bool;
    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page);
    /// The table's answer to what is at a point, for tools that have one.
    fn table_hit(&self, _x: f32, _y: f32) -> Option<table::Hit> {
        None
    }
    fn click(&mut self, id: Id, cx: &Cx<'_>);
    /// The menu for what was clicked with the right button.
    fn menu(&mut self, _id: Id, _cx: &Cx<'_>) -> Vec<menu::Entry> {
        Vec::new()
    }
    /// What the menu key (and Shift+F10) opens the menu of, and where it is: what is
    /// selected, if it is seen.
    fn menu_key(&self) -> Option<(Id, (f32, f32))> {
        None
    }
    fn pick(&mut self, _id: usize, _cx: &Cx<'_>) {}
    fn key(&mut self, _vk: u16, _ctrl: bool, _shift: bool, _cx: &Cx<'_>) -> bool {
        false
    }
    fn char(&mut self, _c: char, _cx: &Cx<'_>) -> bool {
        false
    }
    /// The field that is typed in, where Tab goes on from.
    fn typing(&self) -> Option<Id> {
        None
    }
    fn wheel(&mut self, notches: f32, x: f32, y: f32);
    /// What the footer says, when nothing happened that it should say instead.
    fn footer(&self) -> String;
    fn note(&mut self) -> &mut Option<Note>;
    /// A click waits to be confirmed.
    fn waiting(&self) -> bool {
        false
    }
    fn pane_text(&self, _line: Option<usize>) -> Option<String> {
        None
    }
    /// Sets up something to look at, for `--snapshot`.
    fn demo(&mut self) {}
    /// After what `demo` asked for was read.
    fn settle(&mut self) {}
}

struct Model {
    tool: usize,
    tools: [Option<Box<dyn Tool>>; TOOLS.len()],
    hover: Option<Id>,
    hits: Vec<(Rect, Id)>,
    /// What Enter would click, and where it is, once Tab was pressed.
    spot: Option<(Id, Rect)>,
    opaque: bool,
    elevated: bool,
    win: Option<Win>,
}

impl Model {
    fn open(&mut self, i: usize, r: &Renderer) {
        self.tool = i;
        self.hover = None;
        self.spot = None;
        self.hits.clear();
        if self.tools[i].is_none() {
            let made: crow_render::Result<Box<dyn Tool>> = match i {
                DEVICES => Ok(Box::new(devices::Devices::new())),
                EVENTS => events::Events::new(r).map(|t| Box::new(t) as _),
                SCHEDULE => schedule::Schedule::new(r).map(|t| Box::new(t) as _),
                DISKS => Ok(Box::new(disks::Disks::new())),
                ENVIRONMENT => Ok(Box::new(environment::Environment::new())),
                REGISTRY => registry::Registry::new(r).map(|t| Box::new(t) as _),
                _ => unreachable!(),
            };
            match made {
                Ok(mut t) => {
                    t.refresh(self.win);
                    self.tools[i] = Some(t);
                }
                Err(e) => eprintln!("{}: {e}", TOOLS[i].1),
            }
        }
    }

    fn current(&mut self) -> Option<&mut Box<dyn Tool>> {
        self.tools[self.tool].as_mut()
    }

    fn hit(&self, x: f32, y: f32) -> Option<Id> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, id)| *id)
            .or_else(|| {
                let t = self.tools[self.tool].as_ref()?;
                t.table_hit(x, y).map(Id::Table)
            })
    }

    fn page(size: (f32, f32), title_w: f32) -> Page {
        let x = SIDEBAR_W + PAD;
        // A display that is smaller cuts it off: it has no smaller form.
        let w = (size.0 - x - PAD).max(LEAST.0 - x - PAD);
        let left = x + title_w + 24.0;
        Page {
            bar: Rect::new(left, 38.0, (x + w - left).max(0.0), 36.0),
            body: Rect::new(x, PAGE_Y, w, (size.1 - PAGE_Y - FOOT_H).max(380.0)),
        }
    }

    fn draw(&mut self, c: &mut Canvas<'_>, r: &Renderer, st: &Styles) {
        let (w, h) = c.size();
        c.clear(Color::TRANSPARENT);
        c.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            if self.opaque {
                BASE_OPAQUE
            } else {
                crow_theme::window::base()
            },
        );
        c.fill_rect(Rect::new(0.0, 0.0, SIDEBAR_W, h), SIDEBAR_TINT);
        crow_ui::glass::sheen(c);

        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        let mut ui = Ui::new(c, r, st, self.hover, &mut hits);
        ui.text(
            "Manage",
            &st.strong,
            Rect::new(22.0, 12.0, 180.0, 32.0),
            TEXT,
        );
        for (i, (glyph, label, _)) in TOOLS.iter().enumerate() {
            let y = NAV_Y + i as f32 * NAV_ROW;
            let at = Rect::new(10.0, y, SIDEBAR_W - 20.0, NAV_ROW - 4.0);
            if i == self.tool {
                ui.c.fill_round_rect(at, 8.0, CARD_HOVER);
                let mark = Rect::new(at.x, at.y + 10.0, 3.0, at.h - 20.0);
                ui.c.fill_round_rect(mark, 1.5, ACCENT);
            } else if ui.hot(Id::Nav(i)) {
                ui.c.fill_round_rect(at, 8.0, CARD);
            }
            ui.hit(at, Id::Nav(i));
            let g = Rect::new(at.x + 8.0, at.y, 24.0, at.h);
            ui.glyph(*glyph, &st.glyph, g, TEXT);
            let l = Rect::new(at.x + 40.0, at.y, at.w - 44.0, at.h);
            ui.text(label, &st.nav, l, TEXT);
        }
        let who = if self.elevated {
            "Administrator"
        } else {
            "Without administrator rights"
        };
        let foot = Rect::new(22.0, h - 40.0, SIDEBAR_W - 30.0, 30.0);
        ui.text(who, &st.small, foot, MUTED);

        let title = TOOLS[self.tool].1;
        let title_w = ui.width(title, &st.title);
        let page = Self::page((w, h), title_w);
        let x = page.body.x;
        let at = Rect::new(x, 30.0, page.body.w, 44.0);
        ui.text(title, &st.title, at, TEXT);

        if let Some(t) = &mut self.tools[self.tool] {
            t.draw(&mut ui, page);
            let line = Rect::new(x, h - FOOT_H + 7.0, page.body.w, 30.0);
            let (text, color) = match t.note() {
                Some(Note::Info(s)) => (s.clone(), MUTED),
                Some(Note::Bad(s)) => (s.clone(), RED),
                Some(Note::Admin(s)) => {
                    let label = "Open as administrator";
                    let b = kit::button(Some('\u{EA18}'), label, Id::Elevate, Kind::Primary);
                    ui.buttons_right(line.right(), line.y, line.h, &[b]);
                    (s.clone(), kit::WARN)
                }
                None => (t.footer(), MUTED),
            };
            ui.text(&text, &st.small, line, color);
        }
        // Where it is scrolled away, or gone, Tab goes on from where it was.
        if let Some((id, at)) = &mut self.spot
            && let Some(h) = hits.iter().find(|h| h.1 == *id)
        {
            *at = h.0;
            stops::draw(c, h.0);
        }
        self.hits = hits;
    }

    /// Tab, or Shift+Tab: on to the next thing that can be clicked. The arrows go through
    /// the lists.
    fn tab(&mut self, back: bool) {
        let list = |id: &Id| match id {
            Id::Table(table::Hit::Row(_)) => true,
            Id::Ctl(part, _) => kit::TREES.iter().any(|t| part == t || *part == *t + 1),
            _ => false,
        };
        let mut all: Vec<(Id, Rect)> = Vec::new();
        for (r, id) in self.hits.iter().filter(|h| !list(&h.1)) {
            if !all.iter().any(|a| a.0 == *id) {
                all.push((*id, *r));
            }
        }
        let typing = self.tools[self.tool].as_ref().and_then(|t| t.typing());
        let from = typing.and_then(|id| all.iter().find(|a| a.0 == id).copied());
        self.spot = stops::next(&all, self.spot.or(from), back);
    }
}

struct App {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    renderer: Renderer,
    st: Styles,
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
    caption: crow_ui::caption::Caption,
    /// The context menu, its own window (made when it is first wanted).
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    show_tool: u32,
    start: usize,
    closing: doing::Closing,
}

fn create_menu() -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Manage menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let m = menu::Menu::new(mailbox.clone())?;
    let window = Window::create(&class, &opts, Box::new(m))?;
    Ok((window, class, mailbox))
}

impl App {
    /// The keys that go from one thing to the next, or click it; whether one was used.
    fn keyed(&mut self, win: Win, m: &Msg) -> bool {
        let spot = self.model.spot;
        if m.id == WM_KEYDOWN {
            let k = m.vkey();
            if k == VK_TAB.0 {
                let shift = key_down(VK_SHIFT);
                let its = |t: &mut dyn Tool, cx: &Cx<'_>| t.key(k, false, shift, cx);
                let used = spot.is_none() && self.with_tool(win, (0.0, 0.0), its) == Some(true);
                if !used {
                    self.model.tab(shift);
                }
                win.invalidate();
                return true;
            }
            // Enter and Space are for what has the frame; with another key it is the tool's
            // turn again (Shift, Ctrl and Alt only go with one).
            let for_spot = [VK_RETURN.0, VK_ESCAPE.0, VK_SPACE].contains(&k);
            if spot.is_some() && !for_spot && !(0x10..=0x12).contains(&k) {
                self.model.spot = None;
                win.invalidate();
            }
            return spot.is_some() && for_spot;
        }
        match char::from_u32(m.wparam as u32) {
            Some('\t') => true,
            Some('\r' | ' ') if spot.is_some() => {
                // Not held down: it would confirm what it asks.
                if let Some((id, r)) = spot.filter(|_| !m.repeated()) {
                    self.click(win, id, (r.x + r.w / 2.0, r.y + r.h / 2.0));
                    self.model.spot = spot;
                    win.invalidate();
                }
                true
            }
            Some('\u{1b}') if spot.is_some() => {
                self.model.spot = None;
                win.invalidate();
                true
            }
            _ => false,
        }
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// Runs `f` with the open tool, then sees to what it left behind.
    fn with_tool<R>(
        &mut self,
        win: Win,
        at: (f32, f32),
        f: impl FnOnce(&mut dyn Tool, &Cx<'_>) -> R,
    ) -> Option<R> {
        let cx = Cx {
            win: Some(win),
            r: &self.renderer,
            st: &self.st,
            at,
        };
        let t = self.model.tools[self.model.tool].as_mut()?;
        let r = f(t.as_mut(), &cx);
        if t.waiting() {
            win.set_timer(TIMER_DISARM, 4100);
        }
        win.invalidate();
        Some(r)
    }

    /// Says what went wrong while nobody looked.
    fn say(&mut self, text: String) {
        if let Some(t) = self.model.current() {
            *t.note() = Some(Note::Bad(text));
        }
    }

    fn click(&mut self, win: Win, id: Id, at: (f32, f32)) {
        match id {
            Id::Nav(i) => {
                self.model.open(i, &self.renderer);
                win.invalidate();
            }
            Id::Elevate => {
                let name = TOOLS[self.model.tool].1;
                // Windows' question takes as long as the user does; not on this thread.
                let _ = std::thread::Builder::new()
                    .name("manage-elevate".into())
                    .spawn(move || {
                        let _com = crow_win32::com::init_sta();
                        if elevate(name).is_ok() {
                            win.close();
                        }
                    });
            }
            Id::Fact(i) => {
                self.with_tool(win, at, |t, _| {
                    let Some(text) = t.pane_text(Some(i)) else {
                        return;
                    };
                    *t.note() = Some(match crow_win32::clipboard::set_text(win, &text) {
                        Ok(()) => Note::Info("Copied".into()),
                        Err(e) => Note::failed("Can't copy", &e),
                    });
                });
            }
            id => {
                self.with_tool(win, at, |t, cx| {
                    *t.note() = None;
                    t.click(id, cx);
                });
            }
        }
    }

    fn show_menu(&mut self, win: Win, m: &Msg) {
        let at = Self::point(win, m);
        if let Some(id) = self.model.hit(at.0, at.1) {
            self.menu_for(win, id, at);
        }
    }

    /// The menu key, or Shift+F10: the menu of what is selected.
    fn menu_by_key(&mut self, win: Win) {
        let t = self.model.tools[self.model.tool].as_ref();
        if let Some((id, at)) = t.and_then(|t| t.menu_key()) {
            self.menu_for(win, id, at);
        }
    }

    /// The menu of `id`, at `at`.
    fn menu_for(&mut self, win: Win, id: Id, at: (f32, f32)) {
        let entries = self.with_tool(win, at, |t, cx| t.menu(id, cx));
        let Some(entries) = entries.filter(|e| !e.is_empty()) else {
            return;
        };
        if self.menu.is_none() {
            self.menu = create_menu().ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        let d = win.dpi();
        let (x, y) = (dpi::to_px(at.0, d), dpi::to_px(at.1, d));
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at: win.client_to_screen(x, y),
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
    }
}

/// Opens Manage again with administrator rights, which Windows asks the user for.
fn elevate(tool: &str) -> crow_win32::Result<()> {
    let exe = std::env::current_exe().unwrap_or_default();
    let args = format!("--elevated \"{tool}\"");
    crow_win32::shell::run_as(&exe.to_string_lossy(), &args)
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        let App { caption, model, .. } = self;
        let control = |x, y| model.hit(x, y).is_some();
        if let Some(r) = caption.on_message(win, &m, control) {
            return Some(r);
        }
        if matches!(m.id, WM_KEYDOWN | WM_CHAR) && self.keyed(win, &m) {
            return Some(0);
        }
        match m.id {
            WM_GETMINMAXINFO => {
                crow_ui::caption::least(win, &m, LEAST);
                None
            }
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.model.opaque = !crow_ui::glass::dress(win);
                win.invalidate();
                Some(0)
            }
            id if id == self.show_tool && id != 0 => {
                if m.wparam < TOOLS.len() {
                    self.model.open(m.wparam, &self.renderer);
                    win.invalidate();
                }
                if let Some(t) = self.closing.again(win) {
                    self.say(t);
                }
                Some(0)
            }
            // What is being done is done to its end.
            WM_CLOSE => {
                crow_ui::place::keep(win, CLASS);
                let hidden = self.closing.close(win);
                if hidden {
                    // Only what comes from now on is left for the next window to say.
                    let tools = self.model.tools.iter_mut().flatten();
                    tools.for_each(|t| *t.note() = None);
                }
                hidden.then_some(0)
            }
            WM_QUERYENDSESSION if doing::any() => Some(0),
            WM_ENDSESSION if m.wparam != 0 => {
                crow_ui::place::keep(win, CLASS);
                Some(0)
            }
            WM_CREATE => {
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                self.model.opaque = !crow_ui::glass::dress(win);
                self.surface = Some(Surface::new(win, Backend::Software));
                self.model.win = Some(win);
                self.model.open(self.start, &self.renderer);
                if let Some(t) = doing::left_word(WORD) {
                    self.say(t);
                }
                Some(0)
            }
            kit::READY => {
                let hidden = self.closing.hidden();
                for (t, tool) in self.model.tools.iter_mut().zip(TOOLS) {
                    let Some(t) = t else { continue };
                    t.poll(Some(win));
                    if hidden && let Some(Note::Bad(s) | Note::Admin(s)) = t.note().take() {
                        self.closing.wrong(&format!("{}: {s}", tool.1));
                    }
                }
                if !doing::any() {
                    win.hold_shutdown(None);
                }
                self.closing.settle(win);
                win.invalidate();
                Some(0)
            }
            menu::PICKED => {
                self.with_tool(win, (0.0, 0.0), |t, cx| {
                    *t.note() = None;
                    t.pick(m.wparam, cx);
                });
                Some(0)
            }
            WM_DEVICECHANGE => {
                if m.wparam == DBT_DEVNODES_CHANGED && self.model.tools[DEVICES].is_some() {
                    win.set_timer(TIMER_DEVICES, 800);
                }
                None
            }
            WM_TIMER => {
                win.kill_timer(m.wparam);
                if m.wparam == TIMER_DEVICES
                    && let Some(t) = &mut self.model.tools[DEVICES]
                {
                    t.refresh(Some(win));
                }
                win.invalidate();
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                let App {
                    renderer,
                    st,
                    model,
                    surface,
                    caption,
                    ..
                } = self;
                match surface.as_mut() {
                    Some(s) => {
                        let r = win.paint(|| {
                            s.draw(renderer, |c| {
                                model.draw(c, renderer, st);
                                caption.draw(c, win);
                            })
                        });
                        if let Ok(Frame::DeviceLost) = r {
                            win.invalidate();
                        }
                    }
                    None => win.paint(|| ()),
                }
                Some(0)
            }
            WM_SIZE if m.wparam == SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
                Some(0)
            }
            WM_SIZE | WM_DISPLAYCHANGE => {
                win.invalidate();
                Some(0)
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let (x, y) = Self::point(win, &m);
                let hit = self.model.hit(x, y);
                if hit != self.model.hover {
                    self.model.hover = hit;
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                self.model.spot = None;
                let at = Self::point(win, &m);
                if let Some(id) = self.model.hit(at.0, at.1) {
                    self.click(win, id, at);
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                self.show_menu(win, &m);
                Some(0)
            }
            // The menu key or Shift+F10, which Windows makes this of.
            WM_CONTEXTMENU if m.lparam == -1 => {
                self.menu_by_key(win);
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let (sx, sy) = m.point();
                let (cx, cy) = win.screen_to_client(sx, sy);
                let d = win.dpi();
                let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
                let notches = m.wheel_delta() as f32 / 120.0;
                self.with_tool(win, (x, y), |t, _| t.wheel(notches, x, y));
                self.model.hover = None;
                Some(0)
            }
            WM_KEYDOWN => {
                let (vk, ctrl, shift) = (m.vkey(), key_down(VK_CONTROL), key_down(VK_SHIFT));
                // Ctrl+1 to Ctrl+9: the tools.
                if ctrl && (0x31..0x31 + TOOLS.len() as u16).contains(&vk) {
                    self.model.open((vk - 0x31) as usize, &self.renderer);
                    win.invalidate();
                    return Some(0);
                }
                if vk == VK_F5.0 {
                    self.with_tool(win, (0.0, 0.0), |t, cx| t.refresh(cx.win));
                    return Some(0);
                }
                let used = self.with_tool(win, (0.0, 0.0), |t, cx| t.key(vk, ctrl, shift, cx));
                used.unwrap_or(false).then_some(0)
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(m.wparam as u32) {
                    self.with_tool(win, (0.0, 0.0), |t, cx| t.char(c, cx));
                }
                Some(0)
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_DISARM);
                win.kill_timer(TIMER_DEVICES);
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

/// A tool by a name such as "devices", "tasks" or "regedit" (unit tested).
fn tool_by_name(name: &str) -> Option<usize> {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let want = norm(name);
    if want.is_empty() {
        return None;
    }
    let find = |f: &dyn Fn(&str) -> bool| {
        TOOLS
            .iter()
            .position(|(_, title, names)| f(&norm(title)) || names.iter().any(|n| f(&norm(n))))
    };
    find(&|n| n == want).or_else(|| find(&|n| n.starts_with(&want)))
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let elevated = args.first().is_some_and(|a| a == "--elevated");
    if elevated {
        args.remove(0);
    }
    let shot = match args.first().map(String::as_str) {
        Some("--snapshot") if args.len() >= 2 => {
            args.remove(0);
            Some(args.remove(0))
        }
        _ => None,
    };
    let tool = match args.as_slice() {
        [] => Some(0),
        [name] => tool_by_name(name),
        _ => None,
    };
    let Some(tool) = tool else {
        eprintln!("usage: crowshell-manage [tool] | --snapshot out.png [tool]");
        let names: Vec<_> = TOOLS.iter().map(|t| t.1.to_lowercase()).collect();
        eprintln!("tools: {}", names.join(", "));
        return ExitCode::from(2);
    };
    let result = match shot {
        Some(path) => snapshot(&path, tool),
        None => run(tool, elevated),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn new_model() -> Model {
    Model {
        tool: 0,
        tools: [const { None }; TOOLS.len()],
        hover: None,
        hits: Vec::new(),
        spot: None,
        opaque: false,
        elevated: crow_win32::elevation::elevated(),
        win: None,
    }
}

fn run(tool: usize, elevated: bool) -> crow_win32::Result<()> {
    // One window: an open one switches to the tool asked for and comes forward. The one with
    // administrator rights takes the place of the one that asked for it.
    let show_tool = msg::register(SHOW_TOOL);
    // A check has a window of its own, which the user's never meets.
    let checking = std::env::var_os("CROWSHELL_TEST_MONITOR").is_some();
    let class = if checking { CHECK_CLASS } else { CLASS };
    if let Some(open) = Hwnd::find_by_class(class).filter(|_| !checking) {
        if !elevated {
            open.post(show_tool, tool, 0);
            open.activate();
            return Ok(());
        }
        open.post(WM_CLOSE, 0, 0);
    }
    let renderer = Renderer::new()?;
    let st = Styles::new(&renderer)?;
    let app = App {
        halves: Halves::default(),
        caption: crow_ui::caption::Caption::new(&renderer, NAV_Y)?,
        renderer,
        st,
        model: new_model(),
        surface: None,
        tracking: false,
        menu: None,
        show_tool,
        start: tool,
        closing: doing::Closing::new(WORD),
    };
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus.
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let class = WindowClass::register(class)?;
    let opts = WindowOptions {
        title: "Manage".into(),
        kind: Default::default(),
        width_dips: SIZE.0,
        height_dips: SIZE.1,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None => crow_ui::place::show(&window, CLASS),
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Draws a tool into a picture, when it has read what it shows (at most 20 seconds).
/// `CROWSHELL_SNAPSHOT_DPI` sets the scale; with `CROWSHELL_SNAPSHOT_DEMO` the tool selects
/// something to show.
fn snapshot(path: &str, tool: usize) -> crow_win32::Result<()> {
    let renderer = Renderer::new()?;
    let st = Styles::new(&renderer)?;
    let mut m = new_model();
    m.opaque = crow_ui::shot::looks();
    let t = std::time::Instant::now();
    m.open(tool, &renderer);
    let wait = |m: &mut Model| {
        while let Some(t) = m.current()
            && t.busy()
            && std::time::Instant::now() < limit(20)
        {
            t.poll(None);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if let Some(t) = m.current() {
            t.poll(None);
        }
    };
    wait(&mut m);
    let read = t.elapsed();
    if std::env::var_os("CROWSHELL_SNAPSHOT_DEMO").is_some() {
        if let Some(t) = m.current() {
            t.demo();
        }
        wait(&mut m);
        if let Some(t) = m.current() {
            t.settle();
        }
        wait(&mut m);
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = crow_ui::shot::size(SIZE);
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    // Once to learn the places of things, once for the picture.
    for _ in 0..2 {
        renderer.snapshot(w, h, d, path, |c| m.draw(c, &renderer, &st))?;
    }
    println!(
        "manage snapshot {path}: {}, read in {} ms",
        TOOLS[tool].1,
        read.as_millis()
    );
    Ok(())
}

/// When waiting ends, `seconds` after the first time this was asked.
fn limit(seconds: u64) -> std::time::Instant {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *START.get_or_init(std::time::Instant::now) + std::time::Duration::from_secs(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_by_name() {
        assert_eq!(tool_by_name("devices"), Some(DEVICES));
        assert_eq!(tool_by_name("devmgmt.msc"), Some(DEVICES));
        assert_eq!(tool_by_name("Dev"), Some(DEVICES));
        assert_eq!(tool_by_name("eventvwr.msc"), Some(EVENTS));
        assert_eq!(tool_by_name("tasks"), Some(SCHEDULE));
        assert_eq!(tool_by_name("diskmgmt.msc"), Some(DISKS));
        assert_eq!(tool_by_name("environment"), Some(ENVIRONMENT));
        assert_eq!(tool_by_name("regedit"), Some(REGISTRY));
        assert_eq!(tool_by_name("nope"), None);
        assert_eq!(tool_by_name(""), None);
    }
}
