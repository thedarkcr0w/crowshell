//! The window: what happens to it, and what it does then.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_config::terminal::{Bell, RightClick, Terminal};
use crow_render::{Backend, Frame, Rect, Renderer, Surface};
use crow_ui::field::{Field, Typed};
use crow_ui::{kit, menu};
use crow_win32::cursor::{self, Cursor};
use crow_win32::keys::{Gives, Key};
use crow_win32::msg::{self, *};
use crow_win32::pty::Handed;
use crow_win32::window::Placement;
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowOptions};
use crow_win32::{dpi, dwm, monitor};

use crate::cmds::{self, Cmd};
use crate::find::{self, At};
use crate::keys::{self, Mods, MouseEvent};
use crate::mark;
use crate::model::{self, Change, Hit, Model, SYNC_MS, Select, What, scroll_track};
use crate::over::{Find, Over, OverHit, Palette};
use crate::panes::Divider;
use crate::session::Session;
use crate::vt::{Mouse, PROMPT};
use crate::{MENU_CLASS, MSG_HANDED, MSG_PTY, SNAPSHOT_SIZE, TAB_H};

const TIMER_SNAPSHOT: usize = 1;
const TIMER_RESIZE: usize = 2;
const TIMER_FIT: usize = 3;
const FIT_MS: u32 = 40;
/// Output waiting for the next frame.
const TIMER_OUTPUT: usize = 4;
/// Output is shown at once, but a program that keeps writing is not read more often than this.
const FRAME_MS: u32 = 10;
/// What ConPTY painted for the size before has arrived by now.
const TIMER_SETTLED: usize = 5;
const SETTLED_MS: u32 = 400;
/// A frame a program didn't finish is shown as it is.
const TIMER_SYNC: usize = 6;
const TIMER_FLASH: usize = 7;
const FLASH_MS: u32 = 120;
const TIMER_BLINK: usize = 8;
const BLINK_MS: u32 = 530;
/// Selecting past the edge scrolls.
const TIMER_DRAG: usize = 9;
const DRAG_MS: u32 = 40;
/// Sliding down or up.
const TIMER_SLIDE: usize = 10;
const SLIDE_MS: u32 = 10;
const SLIDE_STEPS: i32 = 12;

const WM_IME_STARTCOMPOSITION: u32 = 0x010D;
const VK_F4: u16 = 0x73;
const VK_SPACE: u16 = 0x20;
/// An input method has the key; a key that is only a character.
const VK_PROCESS: u16 = 0xE5;
const VK_PACKET: u16 = 0xE7;

/// Programs that were handed over, on their way to the window.
pub type Inbox = Arc<Mutex<VecDeque<Handed>>>;

/// What a drag with the mouse is doing.
enum Drag {
    None,
    /// Selecting, in a pane; where the mouse is.
    Select(usize, (f32, f32)),
    /// A button that a program hears of, in a pane.
    Report(usize, u8),
    Divider(Divider),
    /// A tab, from where; it moves once the mouse moved enough.
    Tab(usize, f32, bool),
    /// On a link, which opens when the mouse goes up there.
    Link(String),
    /// The bar of a pane that is scrolled back.
    Bar(usize),
}

pub struct App {
    pub model: Model,
    renderer: Renderer,
    surface: Option<Surface>,
    tracking: bool,
    /// The first half of a character outside the BMP, from `WM_CHAR`.
    surrogate: Option<u16>,
    /// The next `WM_CHAR` belongs to a key already handled in `WM_KEYDOWN`.
    skip_char: bool,
    /// The key whose character comes next.
    typed: Option<Key>,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    /// What its items do.
    picks: Vec<Cmd>,
    pub start: Vec<What>,
    pub reopen: bool,
    /// Its tabs are written down when it goes.
    pub keeps: bool,
    pub inbox: Inbox,
    /// Keeps Windows' programs coming.
    pub server: Option<crow_win32::handoff::Server>,
    /// Size of a snapshot, in DIPs.
    snap_size: (f32, f32),
    /// When output was last read, and whether what came since waits for the next frame.
    read_at: Option<Instant>,
    waiting: bool,
    drag: Drag,
    /// The last cell of a pane a program was told of.
    told: Option<(usize, usize)>,
    /// The last double click.
    doubled: Option<(Instant, (i32, i32))>,
    full: Option<Placement>,
    /// Pixels of a wheel that turns smoothly.
    wheel: f32,
    /// Where it is when it is down, and the steps left until there (or, negative, away).
    slide: Option<(PxRect, i32)>,
    toggle: u32,
    pub maximize: bool,
}

impl App {
    pub fn new(model: Model) -> Self {
        let toggle = match model.quake {
            true => msg::register(crate::TOGGLE_MESSAGE),
            false => 0,
        };
        Self {
            renderer: model.renderer.clone(),
            model,
            surface: None,
            tracking: false,
            surrogate: None,
            skip_char: false,
            typed: None,
            menu: None,
            picks: Vec::new(),
            start: Vec::new(),
            reopen: false,
            keeps: false,
            inbox: Inbox::default(),
            server: None,
            snap_size: SNAPSHOT_SIZE,
            read_at: None,
            waiting: false,
            drag: Drag::None,
            told: None,
            doubled: None,
            full: None,
            wheel: 0.0,
            slide: None,
            toggle,
            maximize: false,
        }
    }

    fn size(&self, win: Win) -> (f32, f32) {
        if self.model.snapshot.is_some() {
            return self.snap_size;
        }
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    fn mods() -> Mods {
        Mods {
            shift: msg::key_down(VK_SHIFT),
            alt: msg::key_down(VK_MENU),
            ctrl: msg::key_down(VK_CONTROL),
        }
    }

    fn refresh(&mut self, win: Win) {
        let title = self.model.window_title();
        if title != self.model.last_title {
            win.set_title(&title);
            self.model.last_title = title;
        }
        win.invalidate();
    }

    fn invalidate(&self, win: Win, r: Rect) {
        let d = win.dpi();
        win.invalidate_rect(PxRect {
            left: dpi::to_px(r.x, d),
            top: dpi::to_px(r.y, d) - 1,
            right: dpi::to_px(r.right(), d),
            bottom: dpi::to_px(r.bottom(), d) + 1,
        });
    }

    /// Reads what the program in a pane wrote, and has what it changed drawn.
    fn output(&mut self, win: Win, id: usize) {
        let change = self.model.on_output(id);
        self.heard(win, id);
        match change {
            Change::Nothing => {}
            Change::Later => win.set_timer(TIMER_SYNC, SYNC_MS as u32),
            Change::Gone => {
                if self.model.close_pane(id) {
                    win.close();
                }
                self.settle_later(win);
                self.refresh(win);
            }
            Change::Part(r) if self.model.window_title() == self.model.last_title => {
                self.invalidate(win, r);
            }
            Change::Part(_) | Change::All => self.refresh(win),
        }
    }

    /// What a program did besides writing: the bell, and text for the clipboard.
    fn heard(&mut self, win: Win, id: usize) {
        let (focused, bell) = (self.model.focused, self.model.cfg.bell);
        let Some(p) = self.model.pane_of_mut(id) else {
            return;
        };
        if let Some(t) = p.term.clipboard.take()
            && focused
        {
            let _ = crow_win32::clipboard::set_text(win, &t);
        }
        let rang = p
            .flash
            .is_some_and(|t| t.elapsed() < Duration::from_millis(u64::from(FLASH_MS)));
        match bell {
            Bell::Nothing => p.flash = None,
            _ if rang => {
                win.set_timer(TIMER_FLASH, FLASH_MS);
                // Not twice for one bell.
                if bell == Bell::Sound && self.model.snapshot.is_none() {
                    crow_win32::soundscheme::play_event(".Default");
                }
            }
            _ => {}
        }
    }

    /// Where the window's frame is: resize edges at the top, the caption buttons, the tabs
    /// (client), and the free title bar (caption: drag, double-click, window menu).
    fn hit_test(&mut self, win: Win, m: &Msg) -> Option<isize> {
        let (sx, sy) = m.point();
        let (cx, cy) = win.screen_to_client(sx, sy);
        let (w, h) = win.client_size_px();
        if cx < 0 || cy < 0 || cx >= w as i32 || cy >= h as i32 {
            return None; // the side and bottom borders: Windows' own
        }
        if self.model.fullscreen {
            return Some(HTCLIENT);
        }
        let frame = crow_win32::window::frame_thickness(win.dpi());
        if !win.hwnd().is_maximized() && !self.model.quake && cy < frame {
            return Some(if cx < 2 * frame {
                HTTOPLEFT
            } else if cx >= w as i32 - 2 * frame {
                HTTOPRIGHT
            } else {
                HTTOP
            });
        }
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
        if y >= TAB_H {
            return Some(HTCLIENT);
        }
        self.model.size = self.size(win);
        Some(match self.model.hit(x, y) {
            Some(Hit::Minimize) => HTMINBUTTON,
            Some(Hit::Maximize) => HTMAXBUTTON,
            Some(Hit::CloseWindow) => HTCLOSE,
            Some(_) => HTCLIENT,
            None if self.model.quake => HTCLIENT,
            None => HTCAPTION,
        })
    }

    fn paint(&mut self, win: Win) {
        self.model.size = self.size(win);
        self.model.maximized = win.hwnd().is_maximized();
        self.model.scale = win.dpi() as f32 / 96.0;
        let App {
            model,
            surface,
            renderer,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let d = win.dpi();
        let r = win.paint_part(|px| {
            let part = Rect::new(
                dpi::to_dips(px.left, d),
                dpi::to_dips(px.top, d),
                dpi::to_dips(px.width(), d),
                dpi::to_dips(px.height(), d),
            );
            let part = (part.w > 0.0).then_some(part);
            surface.draw_part(renderer, part, |c, area| model.draw(c, area))
        });
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    // --- Size ---------------------------------------------------------------------------------

    /// Fits the panes into the window.
    fn fit(&mut self, win: Win) {
        self.model.size = self.size(win);
        self.model.fit();
        self.settle_later(win);
        win.invalidate();
    }

    /// After a size changed: what is painted for the one before soon has arrived.
    fn settle_later(&self, win: Win) {
        win.set_timer(TIMER_SETTLED, SETTLED_MS);
    }

    fn set_zoom(&mut self, win: Win, zoom: f32) {
        self.model.zoom = zoom.clamp(-12.0, 24.0);
        self.model.relook();
        self.settle_later(win);
        win.invalidate();
    }

    fn set_fullscreen(&mut self, win: Win, on: bool) {
        match (on, self.full.take()) {
            (true, None) => {
                self.full = win.enter_fullscreen();
                self.model.fullscreen = self.full.is_some();
            }
            (false, Some(p)) => {
                win.leave_fullscreen(&p);
                self.model.fullscreen = false;
            }
            (_, p) => self.full = p,
        }
        self.fit(win);
    }

    // --- Tabs and panes -----------------------------------------------------------------------

    fn open(&mut self, win: Win, what: What, folder: Option<String>) {
        self.model.size = self.size(win);
        // One that is run as an administrator has a window of its own.
        if let What::Profile(i) = what
            && let Some(p) = self.model.profiles.get(i)
            && p.admin
            && !crow_win32::elevation::elevated()
        {
            let args = format!("\"{}\"", p.name);
            return self.another(win, &args, true);
        }
        let before = self.model.active;
        self.model.open_tab(win, what, folder);
        self.focus_moved(Some(before));
        self.refresh(win);
    }

    /// Another window of Terminal's.
    fn another(&mut self, win: Win, args: &str, elevated: bool) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let exe = exe.to_string_lossy();
        let r = match elevated {
            true => crow_win32::shell::run_as(&exe, args),
            false => crow_win32::shell::run(&exe, args),
        };
        if let Err(e) = r
            && let Some(p) = self.model.pane_mut()
            && !crow_win32::elevated::cancelled(&e)
        {
            p.term.notice(&format!("Can't open it: {}", e.message()));
            win.invalidate();
        }
    }

    /// Tells programs that one pane is typed into and another no longer is.
    fn focus_moved(&self, from_tab: Option<usize>) {
        if !self.model.focused {
            return;
        }
        if let Some(p) = from_tab
            .filter(|t| *t != self.model.active)
            .and_then(|t| self.model.tabs.get(t))
            .map(|t| t.pane())
            && p.term.modes.focus
        {
            p.tell(b"\x1b[O");
        }
        self.tell_focus(true);
    }

    fn tell_focus(&self, on: bool) {
        if let Some(p) = self.model.pane()
            && p.term.modes.focus
        {
            p.tell(if on { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    fn focus_pane(&mut self, win: Win, id: usize) {
        let from = match self.model.tab() {
            Some(t) if t.active != id => t.active,
            _ => return,
        };
        self.tell_focus(false);
        if let Some(t) = self.model.tab_mut() {
            t.active = id;
        }
        let _ = from;
        if self.model.focused {
            self.tell_focus(true);
        }
        self.refresh(win);
    }

    fn switch(&mut self, win: Win, i: usize) {
        let before = self.model.active;
        self.model.switch(i);
        self.focus_moved(Some(before));
        if matches!(self.model.over, Over::Find(_)) {
            self.model.over = Over::None;
        }
        self.refresh(win);
    }

    fn close_tab(&mut self, win: Win, i: usize) {
        self.model.over = Over::None;
        if self.model.close_tab(i) {
            win.close();
        }
        self.focus_moved(None);
        self.refresh(win);
    }

    fn close_pane(&mut self, win: Win, id: usize) {
        self.model.over = Over::None;
        if self.model.close_pane(id) {
            win.close();
        }
        self.settle_later(win);
        self.focus_moved(None);
        self.refresh(win);
    }

    // --- Text ---------------------------------------------------------------------------------

    fn send(&mut self, win: Win, bytes: &[u8]) {
        self.model.dark = false;
        if let Some(p) = self.model.pane_mut()
            && p.send(bytes)
        {
            win.invalidate();
        }
    }

    fn copy(&mut self, win: Win) -> bool {
        let Some(p) = self.model.pane_mut() else {
            return false;
        };
        match p.selected() {
            Some(s) => {
                let _ = crow_win32::clipboard::set_text(win, &s);
                (p.selection, p.marking) = (None, false);
                win.invalidate();
                true
            }
            None => false,
        }
    }

    fn paste(&mut self, win: Win) {
        if let Some(text) = crow_win32::clipboard::get_text(win) {
            let ask = self.model.cfg.ask_paste;
            let lines = keys::lines_to_run(&text);
            let safe = self
                .model
                .pane()
                .is_none_or(|p| p.term.modes.bracketed_paste);
            if ask && lines > 1 && !safe {
                self.model.over = Over::Ask(text, lines);
                win.invalidate();
            } else {
                self.paste_text(win, &text);
            }
        }
    }

    fn paste_text(&mut self, win: Win, text: &str) {
        let bracketed = self
            .model
            .pane()
            .is_some_and(|p| p.term.modes.bracketed_paste);
        self.send(win, &keys::pasted(text, bracketed));
    }

    /// Saves all there is to a file the user names.
    fn export(&mut self) {
        let Some(p) = self.model.pane() else { return };
        let text = p.term.everything() + "\r\n";
        let name: String = p
            .title()
            .chars()
            .map(|c| if "\\/:*?\"<>|".contains(c) { ' ' } else { c })
            .take(60)
            .collect();
        let name = format!("{}.txt", name.trim());
        let _ = std::thread::Builder::new()
            .name("export".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let kinds = [("Text", "*.txt")];
                if let Some(f) = crow_win32::pick::save(None, &kinds, None, &name, "txt") {
                    let _ = std::fs::write(f, text);
                }
            });
    }

    fn open_link(&self, uri: &str) {
        let lower = uri.to_ascii_lowercase();
        // Nothing that runs a program.
        let safe = ["http://", "https://", "mailto:", "ftp://"];
        if safe.iter().any(|s| lower.starts_with(s)) {
            let uri = uri.to_string();
            let _ = std::thread::Builder::new()
                .name("link".into())
                .spawn(move || {
                    let _com = crow_win32::com::init_sta();
                    let _ = crow_win32::shell::open(&uri);
                });
        } else if lower.starts_with("file://")
            && let Some(p) = crate::vt::path_of_url(uri)
        {
            // Looked at on a thread: of a share that is gone Windows says nothing for 20 s.
            let _ = std::thread::Builder::new()
                .name("link".into())
                .spawn(move || {
                    let files = crow_win32::filesapp::companion("crowshell-files.exe");
                    if let Some(files) = files
                        && std::path::Path::new(&p).exists()
                    {
                        let _ = std::process::Command::new(files)
                            .arg("--select")
                            .arg(p)
                            .spawn();
                    }
                });
        }
    }

    // --- What lies over the window ------------------------------------------------------------

    fn find(&mut self, win: Win) {
        let Some(p) = self.model.pane() else { return };
        let (id, chosen) = (p.id, p.selected());
        let mut field = Field::default();
        if let Some(t) = chosen.filter(|t| !t.contains('\n')) {
            field.set(&t);
        } else if let Over::Find(f) = &self.model.over {
            field.set(&f.field.text);
        }
        field.select_all();
        self.model.over = Over::Find(Find {
            field,
            typing: true,
            case: false,
            pane: id,
            found: Vec::new(),
            at: 0,
            seen: (0, 0),
        });
        self.model.search();
        win.invalidate();
    }

    fn close_over(&mut self, win: Win) {
        if let Over::Name(i, f) = &self.model.over {
            let (i, name) = (*i, f.text.trim().to_string());
            if let Some(t) = self.model.tabs.get_mut(i) {
                t.name = (!name.is_empty()).then_some(name);
            }
        }
        self.model.over = Over::None;
        self.model.hits.clear();
        self.refresh(win);
    }

    /// Typing goes to what lies over the window.
    fn over_types(&self) -> bool {
        match &self.model.over {
            Over::None => false,
            Over::Find(f) => f.typing,
            _ => true,
        }
    }

    fn over_key(&mut self, win: Win, vk: u16, m: Mods) -> bool {
        let field = match &mut self.model.over {
            Over::None => return false,
            Over::Ask(..) => {
                match vk {
                    v if v == VK_RETURN.0 => self.over_click(win, OverHit::Yes),
                    v if v == VK_ESCAPE.0 => self.over_click(win, OverHit::No),
                    _ => {}
                }
                return true;
            }
            Over::Find(f) => {
                match vk {
                    v if v == VK_RETURN.0 => {
                        self.model.find_next(m.shift);
                        win.invalidate();
                        return true;
                    }
                    v if v == VK_UP.0 || v == VK_DOWN.0 => {
                        self.model.find_next(vk == VK_DOWN.0);
                        win.invalidate();
                        return true;
                    }
                    v if v == VK_ESCAPE.0 => {
                        self.close_over(win);
                        return true;
                    }
                    _ => {}
                }
                &mut f.field
            }
            Over::Palette(p) => {
                match vk {
                    v if v == VK_RETURN.0 => {
                        let c = p.chosen();
                        self.close_over(win);
                        if let Some(c) = c {
                            self.run(win, c);
                        }
                        return true;
                    }
                    v if v == VK_UP.0 => p.pick(-1),
                    v if v == VK_DOWN.0 => p.pick(1),
                    v if v == VK_PRIOR.0 => p.pick(-5),
                    v if v == VK_NEXT.0 => p.pick(5),
                    v if v == VK_ESCAPE.0 => {
                        self.close_over(win);
                        return true;
                    }
                    _ => {
                        let t = p.field.key(vk, m.ctrl, m.shift);
                        if t == Typed::Changed {
                            p.search();
                        }
                        if t != Typed::No {
                            win.invalidate();
                        }
                        return false;
                    }
                }
                win.invalidate();
                return true;
            }
            Over::Name(_, f) => {
                match vk {
                    v if v == VK_RETURN.0 => {
                        self.close_over(win);
                        return true;
                    }
                    v if v == VK_ESCAPE.0 => {
                        self.model.over = Over::None;
                        self.model.hits.clear();
                        win.invalidate();
                        return true;
                    }
                    _ => {}
                }
                f
            }
        };
        match field.key(vk, m.ctrl, m.shift) {
            Typed::No => return false,
            Typed::Changed => self.model.search(),
            Typed::Yes => {}
        }
        win.invalidate();
        false // its character comes, too
    }

    fn over_char(&mut self, win: Win, c: char) {
        if matches!(c, '\r' | '\t' | '\u{1b}') {
            return;
        }
        let changed = match &mut self.model.over {
            Over::Find(f) => f.field.char(c, Some(win)),
            Over::Palette(p) => {
                let t = p.field.char(c, Some(win));
                if t == Typed::Changed {
                    p.search();
                }
                t
            }
            Over::Name(_, f) => f.char(c, Some(win)),
            _ => Typed::No,
        };
        if changed == Typed::Changed {
            self.model.search();
        }
        if changed != Typed::No {
            win.invalidate();
        }
    }

    fn over_click(&mut self, win: Win, h: OverHit) {
        let at = monitor::cursor().map(|(x, y)| win.screen_to_client(x, y));
        let d = win.dpi();
        let at = at.map_or((0.0, 0.0), |(x, y)| {
            (dpi::to_dips(x, d), dpi::to_dips(y, d))
        });
        match h {
            OverHit::Body => {}
            OverHit::Field => {
                let cx = kit::Cx {
                    win: Some(win),
                    r: &self.renderer,
                    st: &self.model.styles,
                    at,
                    size: self.model.size,
                };
                match &mut self.model.over {
                    Over::Find(f) => {
                        f.typing = true;
                        f.field.press(&cx, false);
                    }
                    Over::Palette(p) => p.field.press(&cx, false),
                    Over::Name(_, f) => f.press(&cx, false),
                    _ => {}
                }
            }
            OverHit::Before => self.model.find_next(false),
            OverHit::Next => self.model.find_next(true),
            OverHit::Case => {
                if let Over::Find(f) = &mut self.model.over {
                    f.case = !f.case;
                }
                self.model.search();
            }
            OverHit::Close => self.close_over(win),
            OverHit::Line(n) => {
                if let Over::Palette(p) = &mut self.model.over {
                    p.picked = n;
                    let c = p.chosen();
                    self.close_over(win);
                    if let Some(c) = c {
                        self.run(win, c);
                    }
                }
            }
            OverHit::Yes | OverHit::No => {
                if let Over::Ask(text, _) = std::mem::take(&mut self.model.over)
                    && h == OverHit::Yes
                {
                    self.paste_text(win, &text);
                }
                self.model.hits.clear();
            }
        }
        win.invalidate();
    }

    // --- Menus --------------------------------------------------------------------------------

    /// Shows a menu whose items are what Terminal can do.
    fn show_menu(&mut self, win: Win, entries: Vec<menu::Entry>, at: (i32, i32)) {
        if self.menu.is_none() {
            self.menu = create_menu().ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
    }

    fn item(&mut self, c: Cmd, glyph: char, label: &str) -> menu::Entry {
        self.picks.push(c);
        menu::Entry::Item {
            id: self.picks.len(),
            glyph,
            label: label.into(),
            danger: false,
        }
    }

    fn profile_menu(&mut self, win: Win) {
        self.picks.clear();
        let mut entries = vec![menu::Entry::Header("New tab".into())];
        for i in 0..self.model.profiles.len() {
            let p = &self.model.profiles[i];
            if p.hidden {
                continue;
            }
            let (glyph, mut label) = (p.glyph, p.name.clone());
            if i < 9 {
                label = format!("{label}    Ctrl+Shift+{}", i + 1);
            }
            entries.push(self.item(Cmd::Open(i), glyph, &label));
        }
        entries.push(menu::Entry::Separator);
        for (c, glyph, label) in [
            (Cmd::SplitRight, '\u{E745}', "Split to the right"),
            (Cmd::SplitDown, '\u{E744}', "Split down"),
            (Cmd::Palette, '\u{E721}', "All commands    Ctrl+Shift+P"),
            (Cmd::Settings, '\u{E713}', "Settings    Ctrl+,"),
        ] {
            entries.push(self.item(c, glyph, label));
        }
        self.model.size = self.size(win);
        let r = self.model.profiles_rect();
        let d = win.dpi();
        let at = win.client_to_screen(dpi::to_px(r.x, d), dpi::to_px(r.bottom() + 4.0, d));
        self.show_menu(win, entries, at);
    }

    fn tab_menu(&mut self, win: Win, at: (i32, i32)) {
        self.picks.clear();
        let mut entries = vec![
            self.item(Cmd::Rename, '\u{E8AC}', "Rename"),
            self.item(Cmd::Duplicate, '\u{E8C8}', "Duplicate"),
            self.item(Cmd::SplitRight, '\u{E745}', "Split to the right"),
            self.item(Cmd::SplitDown, '\u{E744}', "Split down"),
        ];
        let mut colors = Vec::new();
        for (i, (name, _)) in cmds::TAB_COLORS.iter().enumerate() {
            colors.push(self.item(Cmd::Color(Some(i)), '\u{E91F}', name));
        }
        colors.push(self.item(Cmd::Color(None), '\u{E711}', "None"));
        entries.push(menu::Entry::Sub {
            glyph: '\u{E790}',
            picture: None,
            label: "Color".into(),
            entries: colors,
        });
        entries.push(menu::Entry::Separator);
        entries.push(self.item(Cmd::CloseTab, '\u{E711}', "Close"));
        if self.model.tabs.len() > 1 {
            entries.push(self.item(Cmd::CloseOthers, '\u{E711}', "Close the others"));
        }
        if self.model.active + 1 < self.model.tabs.len() {
            entries.push(self.item(Cmd::CloseRight, '\u{E711}', "Close those to the right"));
        }
        self.show_menu(win, entries, at);
    }

    fn text_menu(&mut self, win: Win, at: (i32, i32)) {
        self.picks.clear();
        let chosen = self.model.pane().is_some_and(|p| p.selection.is_some());
        let mut entries = Vec::new();
        if chosen {
            entries.push(self.item(Cmd::Copy, '\u{E8C8}', "Copy"));
        }
        for (c, glyph, label) in [
            (Cmd::Paste, '\u{E77F}', "Paste"),
            (Cmd::SelectAll, '\u{E8B3}', "Select all"),
            (Cmd::Find, '\u{E721}', "Find"),
        ] {
            entries.push(self.item(c, glyph, label));
        }
        entries.push(menu::Entry::Separator);
        for (c, glyph, label) in [
            (Cmd::SplitRight, '\u{E745}', "Split to the right"),
            (Cmd::SplitDown, '\u{E744}', "Split down"),
            (Cmd::SplitSame, '\u{E8C8}', "Duplicate pane"),
            (Cmd::Clear, '\u{E894}', "Clear everything"),
            (Cmd::Export, '\u{E74E}', "Save the text to a file"),
            (Cmd::OpenFolder, '\u{E838}', "Open the folder in Files"),
        ] {
            entries.push(self.item(c, glyph, label));
        }
        if self.model.tab().is_some_and(|t| t.panes.len() > 1) {
            entries.push(self.item(Cmd::PaneToTab, '\u{E8A7}', "Move to a new tab"));
        }
        entries.push(self.item(Cmd::ClosePane, '\u{E711}', "Close"));
        self.show_menu(win, entries, at);
    }

    // --- Commands -----------------------------------------------------------------------------

    /// Does something; false when there is nothing to do (a program may want the key).
    fn run(&mut self, win: Win, c: Cmd) -> bool {
        self.model.size = self.size(win);
        let here = self.model.pane().and_then(|p| p.now_in());
        match c {
            Cmd::NewTab => self.open(win, What::Profile(self.model.usual()), None),
            Cmd::Open(i) => {
                if i >= self.model.profiles.len() {
                    return false;
                }
                self.open(win, What::Profile(i), None);
            }
            Cmd::NewWindow => self.another(win, "", false),
            Cmd::Elevated => self.another(win, "", true),
            Cmd::Duplicate => {
                let what = self.same();
                self.open(win, what, here);
            }
            Cmd::SplitRight | Cmd::SplitDown => {
                let what = self.same();
                self.split(win, c == Cmd::SplitRight, what, here);
            }
            Cmd::SplitOpen(i) => self.split(win, self.wider(), What::Profile(i), None),
            Cmd::SplitSame => {
                let what = self.same();
                self.split(win, self.wider(), what, here);
            }
            Cmd::ClosePane => {
                if let Some(id) = self.model.pane().map(|p| p.id) {
                    self.close_pane(win, id);
                }
            }
            Cmd::Restart => {
                let Some(id) = self.model.pane().filter(|p| p.exited).map(|p| p.id) else {
                    return false; // the program's key
                };
                if !self.model.restart(win, id) {
                    return false;
                }
                self.refresh(win);
            }
            Cmd::CloseTab => self.close_tab(win, self.model.active),
            Cmd::CloseOthers => {
                let keep = self.model.active;
                for i in (0..self.model.tabs.len()).rev().filter(|i| *i != keep) {
                    self.model.close_tab(i);
                }
                self.refresh(win);
            }
            Cmd::CloseRight => {
                let keep = self.model.active;
                if keep + 1 >= self.model.tabs.len() {
                    return false;
                }
                for i in (keep + 1..self.model.tabs.len()).rev() {
                    self.model.close_tab(i);
                }
                self.refresh(win);
            }
            Cmd::Focus(side) => {
                let places = self.model.places();
                let Some(t) = self.model.tab() else {
                    return false;
                };
                if t.panes.len() < 2 {
                    return false; // the program's key
                }
                if let Some(id) = crate::panes::neighbor(&places, t.active, side) {
                    self.focus_pane(win, id);
                }
            }
            Cmd::Push(side) => {
                let Some(t) = self.model.tab_mut().filter(|t| t.panes.len() > 1) else {
                    return false;
                };
                if t.root.push(t.active, side, 0.04) {
                    self.fit(win);
                }
            }
            Cmd::ZoomPane => {
                if let Some(t) = self.model.tab_mut().filter(|t| t.panes.len() > 1) {
                    t.zoomed = !t.zoomed;
                    self.fit(win);
                }
            }
            Cmd::PaneToTab => {
                if !self.model.pane_to_tab() {
                    return false;
                }
                self.settle_later(win);
                self.refresh(win);
            }
            Cmd::NextTab | Cmd::BeforeTab => {
                let n = self.model.tabs.len();
                if n > 1 {
                    let step = if c == Cmd::NextTab { 1 } else { n - 1 };
                    self.switch(win, (self.model.active + step) % n);
                }
            }
            Cmd::Tab(i) => {
                if i >= self.model.tabs.len() {
                    return false;
                }
                self.switch(win, i);
            }
            Cmd::MoveTab(right) => {
                let a = self.model.active;
                let to = if right { a + 1 } else { a.wrapping_sub(1) };
                self.model.move_tab(a, to);
                win.invalidate();
            }
            Cmd::Rename => {
                let i = self.model.active;
                if let Some(t) = self.model.tabs.get(i) {
                    let mut f = Field::with(&t.title());
                    f.select_all();
                    self.model.over = Over::Name(i, f);
                }
                win.invalidate();
            }
            Cmd::Color(i) => {
                if let Some(t) = self.model.tab_mut() {
                    t.color = i.map(|i| cmds::TAB_COLORS[i].1);
                }
                win.invalidate();
            }
            Cmd::Find => self.find(win),
            Cmd::Copy => return self.copy(win),
            Cmd::Paste => self.paste(win),
            Cmd::SelectAll => {
                if let Some(p) = self.model.pane_mut() {
                    let last = p.term.end_line() - 1;
                    p.selection = Some(Select {
                        from: (p.term.first_line(), 0),
                        to: (last, p.term.size().0 - 1),
                        block: false,
                    });
                }
                win.invalidate();
            }
            Cmd::SelectCommand => {
                let Some(p) = self.model.pane_mut() else {
                    return false;
                };
                let Some((from, to)) = find::last_command(&p.term) else {
                    return false;
                };
                p.selection = Some(Select {
                    from,
                    to,
                    block: false,
                });
                p.marking = false;
                p.show_line(from.0);
                self.copy_selected(win, true);
                win.invalidate();
            }
            Cmd::Mark => {
                let Some(p) = self.model.pane_mut() else {
                    return false;
                };
                if p.marking && p.selection.is_some() {
                    (p.selection, p.marking) = (None, false);
                } else {
                    // Where the cursor is, or the top of what is seen.
                    let at = match p.offset {
                        0 => (p.term.screen_line() + p.term.cursor.0, p.term.cursor.1),
                        o => (p.term.screen_line().saturating_sub(o), 0),
                    };
                    p.selection.get_or_insert(Select {
                        from: at,
                        to: at,
                        block: false,
                    });
                    p.marking = true;
                }
                win.invalidate();
            }
            Cmd::Clear => {
                let cmd = self.model.pane().is_some_and(|p| {
                    let line = p.profile.and_then(|i| self.model.profiles.get(i));
                    line.is_none_or(|l| l.command.to_lowercase().contains("cmd.exe"))
                });
                if let Some(p) = self.model.pane_mut() {
                    p.term.forget();
                    (p.offset, p.selection) = (0, None);
                    // Shells that know it clear the screen, too.
                    if !p.term.alt_screen() && !cmd {
                        p.tell(b"\x0c");
                    }
                }
                win.invalidate();
            }
            Cmd::Bigger => self.set_zoom(win, self.model.zoom + 1.0),
            Cmd::Smaller => self.set_zoom(win, self.model.zoom - 1.0),
            Cmd::UsualSize => self.set_zoom(win, 0.0),
            Cmd::LineUp => return self.scroll(win, 1),
            Cmd::LineDown => return self.scroll(win, -1),
            Cmd::PageUp | Cmd::PageDown => {
                let rows = self.model.pane().map_or(1, |p| p.term.size().1);
                let page = rows.saturating_sub(1).max(1) as isize;
                self.scroll(win, if c == Cmd::PageUp { page } else { -page });
            }
            Cmd::Top => return self.scroll(win, isize::MAX / 2),
            Cmd::Bottom => {
                let back = self.model.pane().is_some_and(|p| p.offset > 0);
                if !back {
                    return false;
                }
                self.scroll(win, isize::MIN / 2);
            }
            Cmd::PromptUp | Cmd::PromptDown => return self.show_prompt(win, c == Cmd::PromptUp),
            Cmd::Fullscreen => self.set_fullscreen(win, !self.model.fullscreen),
            Cmd::Palette => {
                let all = cmds::all(&self.model.profiles);
                self.model.over = Over::Palette(Palette::new(all));
                win.invalidate();
            }
            Cmd::Settings => {
                let exe = crow_win32::filesapp::companion("crowshell-settings.exe");
                if let Some(exe) = exe {
                    let _ = crow_win32::shell::run(&exe.to_string_lossy(), "terminal");
                }
            }
            Cmd::Export => self.export(),
            Cmd::OpenFolder => {
                let Some(folder) = here.filter(|f| windows_path(f)) else {
                    return false;
                };
                // Looked at on a thread: a share that is gone keeps Windows quiet for 20 s.
                let _ = std::thread::Builder::new()
                    .name("folder".into())
                    .spawn(move || {
                        let files = crow_win32::filesapp::companion("crowshell-files.exe");
                        if let Some(files) = files
                            && std::path::Path::new(&folder).is_dir()
                        {
                            let _ = std::process::Command::new(files).arg(folder).spawn();
                        }
                    });
            }
        }
        true
    }

    /// What runs in the active pane, to be run again.
    fn same(&self) -> What {
        match self.model.pane() {
            Some(p) => match (&p.command, p.profile) {
                (Some(c), _) => What::Line(c.clone(), p.name.clone()),
                (None, Some(i)) => What::Profile(i),
                (None, None) => What::Profile(self.model.usual()),
            },
            None => What::Profile(self.model.usual()),
        }
    }

    /// Whether a new pane goes beside the active one rather than below it: where there is
    /// more room.
    fn wider(&self) -> bool {
        let pane = self.model.pane().and_then(|p| self.model.place_of(p.id));
        pane.is_none_or(|r| r.w > r.h * 1.4)
    }

    fn split(&mut self, win: Win, beside: bool, what: What, folder: Option<String>) {
        self.tell_focus(false);
        self.model.split(win, beside, what, folder);
        self.settle_later(win);
        self.refresh(win);
    }

    fn scroll(&mut self, win: Win, lines: isize) -> bool {
        let moved = self.model.pane_mut().is_some_and(|p| p.scroll(lines));
        if moved {
            win.invalidate();
        }
        moved
    }

    /// Scrolls to the prompt before what is seen, or the one after.
    fn show_prompt(&mut self, win: Win, up: bool) -> bool {
        let Some(p) = self.model.pane_mut() else {
            return false;
        };
        let top = p.term.screen_line() - p.offset;
        let marked = |n: &usize| p.term.marks(*n) & PROMPT != 0;
        let to = match up {
            true => (p.term.first_line()..top).rev().find(marked),
            false => (top + 1..p.term.end_line()).find(marked),
        };
        let Some(n) = to else { return false };
        p.offset = p.term.screen_line().saturating_sub(n).min(p.term.back());
        win.invalidate();
        true
    }

    // --- Keys ---------------------------------------------------------------------------------

    fn key_down(&mut self, win: Win, m: &Msg) -> bool {
        self.skip_char = false;
        self.typed = None;
        let k = Key::of(m);
        let vk = k.vk;
        let mods = Mods {
            shift: k.shift,
            alt: k.alt,
            ctrl: k.ctrl,
        };
        if vk == VK_CONTROL.0 {
            self.look_for_link(win, true);
        }
        if self.over_types() && !(k.ctrl && k.shift) {
            let done = self.over_key(win, vk, mods);
            self.skip_char = done && matches!(vk, 0x0D | 0x1B);
            return done || !k.alt;
        }
        // Alt+F4 is Windows'.
        if vk == VK_F4 && k.alt {
            return false;
        }
        if !k.alt && self.mark_key(win, vk, mods) {
            self.skip_char = true;
            return true;
        }
        if !k.alt_gr
            && let Some(c) = cmds::of_keys(vk, k.ctrl, k.shift, k.alt)
            && self.run(win, c)
        {
            self.skip_char = true;
            return true;
        }
        let Some(p) = self.model.pane() else {
            return false;
        };
        if p.exited {
            if vk == VK_RETURN.0 {
                let id = p.id;
                self.close_pane(win, id);
                self.skip_char = true;
                return true;
            }
            return false;
        }
        if p.term.modes.win32_input {
            return self.key_as_it_is(win, k);
        }
        let app_cursor = p.term.modes.app_cursor;
        let bytes: Option<Vec<u8>> = match vk {
            0x08 => Some(if k.ctrl { vec![0x08] } else { vec![0x7f] }),
            0x1B => Some(vec![0x1b]),
            0x09 if k.shift => Some(b"\x1b[Z".to_vec()),
            0x0D if k.alt => Some(b"\x1b\r".to_vec()),
            // Ctrl+Space: NUL (PowerShell's completion menu).
            VK_SPACE if k.ctrl => Some(vec![0]),
            _ => keys::sequence(vk, mods, app_cursor),
        };
        let Some(b) = bytes else { return false };
        self.skip_char = matches!(vk, 0x08 | 0x1B | 0x09 | 0x0D | VK_SPACE);
        self.send(win, &b);
        true
    }

    /// A key in mark mode; whether it was taken. Moves go to the selection's end (and its start,
    /// without Shift), Enter copies, Esc leaves; what is typed leaves and goes to the program.
    fn mark_key(&mut self, win: Win, vk: u16, m: Mods) -> bool {
        let Some(p) = self.model.pane_mut().filter(|p| p.marking) else {
            return false;
        };
        let Some(s) = p.selection.as_mut() else {
            p.marking = false;
            return false;
        };
        if let Some(to) = mark::of_key(vk, m.ctrl).map(|mv| mark::moved(&p.term, s.to, mv)) {
            s.to = to;
            if !m.shift {
                s.from = to;
            }
            p.show_line(to.0);
            win.invalidate();
            return true;
        }
        match vk {
            v if v == VK_RETURN.0 => {
                self.copy(win);
                if let Some(p) = self.model.pane_mut() {
                    (p.selection, p.marking) = (None, false);
                }
                win.invalidate();
                true
            }
            v if v == VK_ESCAPE.0 => {
                (p.selection, p.marking) = (None, false);
                win.invalidate();
                true
            }
            // Shift, Ctrl and Alt alone change nothing; with Ctrl, a command may be meant.
            0x10..=0x12 => true,
            _ if m.ctrl => false,
            _ => {
                (p.selection, p.marking) = (None, false);
                win.invalidate();
                false
            }
        }
    }

    /// Tells ConPTY of a key as it asked to be told: with all there is to it.
    fn key_as_it_is(&mut self, win: Win, k: Key) -> bool {
        if matches!(k.vk, VK_PROCESS | VK_PACKET) {
            return false; // its character comes
        }
        // A character's number, typed with Alt: that character comes when Alt goes up.
        if k.alt && !k.ctrl && matches!(k.vk, 0x60..=0x69) {
            return true;
        }
        let unit = match k.gives() {
            Gives::Nothing => 0,
            // Text comes as `WM_CHAR`: that knows accents and input methods.
            Gives::Char(u) if u >= 0x20 && u != 0x7F => {
                // The window's menu.
                if k.vk == VK_SPACE && k.alt && !k.ctrl {
                    return false;
                }
                self.typed = Some(k);
                return false;
            }
            Gives::Later => {
                self.typed = Some(k);
                return false;
            }
            Gives::Char(u) => u,
        };
        let bytes = keys::win32(k.vk, k.scan, unit, true, k.state, k.repeat);
        // Shift, Ctrl, Alt and the locks alone change nothing.
        if matches!(k.vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91) {
            if let Some(p) = self.model.pane() {
                p.tell(&bytes);
            }
        } else {
            self.skip_char = unit != 0;
            self.send(win, &bytes);
        }
        true
    }

    fn key_up(&mut self, win: Win, m: &Msg) -> bool {
        let k = Key::of(m);
        if k.vk == VK_CONTROL.0 {
            self.look_for_link(win, false);
        }
        if self.over_types() || matches!(k.vk, VK_PROCESS | VK_PACKET) {
            return false;
        }
        if k.alt && matches!(k.vk, 0x60..=0x69) {
            return false;
        }
        if let Some(p) = self.model.pane()
            && p.term.modes.win32_input
        {
            let unit = match k.gives() {
                Gives::Char(u) => u,
                _ => 0,
            };
            p.tell(&keys::win32(k.vk, k.scan, unit, false, k.state, 1));
        }
        // Alt alone would open the window's menu.
        k.vk == VK_MENU.0
    }

    fn on_char(&mut self, win: Win, unit: u16, alt: bool) {
        if std::mem::take(&mut self.skip_char) {
            return;
        }
        let k = self.typed.take();
        let ch = if (0xD800..0xDC00).contains(&unit) {
            self.surrogate = Some(unit);
            return;
        } else if (0xDC00..0xE000).contains(&unit) {
            let Some(hi) = self.surrogate.take() else {
                return;
            };
            char::decode_utf16([hi, unit]).next().and_then(Result::ok)
        } else {
            char::from_u32(u32::from(unit))
        };
        let Some(ch) = ch else { return };
        if self.over_types() {
            return self.over_char(win, ch);
        }
        let Some(p) = self.model.pane() else { return };
        if p.exited {
            return;
        }
        if let Some(k) = k.filter(|_| p.term.modes.win32_input && (ch as u32) < 0x1_0000) {
            let bytes = keys::win32(k.vk, k.scan, unit, true, k.state, k.repeat);
            return self.send(win, &bytes);
        }
        let mut buf = [0u8; 4];
        let mut bytes = Vec::with_capacity(5);
        if alt {
            bytes.push(0x1b);
        }
        bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        self.send(win, &bytes);
    }

    // --- The mouse ----------------------------------------------------------------------------

    /// Tells a program of the mouse, if it wants to know; whether it did.
    fn report(&mut self, id: usize, ev: MouseEvent, x: f32, y: f32) -> bool {
        let mods = Self::mods();
        let Some(p) = self.model.pane_of(id) else {
            return false;
        };
        // Shift keeps the mouse to Terminal.
        if p.term.modes.mouse == Mouse::Off || p.offset > 0 || p.exited || mods.shift {
            return false;
        }
        let Some(cell) = self.model.view_cell(id, x, y) else {
            return false;
        };
        if matches!(ev, MouseEvent::Move(_)) {
            if self.told == Some(cell) {
                return true;
            }
            self.told = Some(cell);
        }
        let Some(p) = self.model.pane_of(id) else {
            return false;
        };
        match keys::mouse(ev, cell, mods, &p.term.modes) {
            Some(b) => p.tell(&b),
            None => return matches!(ev, MouseEvent::Move(_)),
        }
        true
    }

    /// The pane under a point.
    fn pane_at(&self, x: f32, y: f32) -> Option<usize> {
        match self.model.hit(x, y) {
            Some(Hit::Grid(id) | Hit::Bar(id) | Hit::Back(id)) => Some(id),
            _ => None,
        }
    }

    /// The link under the mouse, while Ctrl is down.
    fn look_for_link(&mut self, win: Win, ctrl: bool) {
        let at = monitor::cursor().map(|(x, y)| win.screen_to_client(x, y));
        let d = win.dpi();
        let found = at.filter(|_| ctrl).and_then(|(x, y)| {
            let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
            let id = self.pane_at(x, y)?;
            let cell = self.model.cell_at(id, x, y)?;
            let l = find::link(&self.model.pane_of(id)?.term, cell)?;
            Some((id, l.0, l.1))
        });
        if found != self.model.link {
            self.model.link = found;
            cursor::set(match found {
                Some(_) => Cursor::Hand,
                None => Cursor::Text,
            });
            win.invalidate();
        }
    }

    fn press(&mut self, win: Win, m: &Msg) {
        self.model.size = self.size(win);
        let (x, y) = Self::point(win, m);
        let hit = self.model.hit(x, y);
        if let (Over::Find(f), Some(Hit::Grid(_) | Hit::Tab(_))) = (&mut self.model.over, hit) {
            f.typing = false;
        }
        match hit {
            Some(Hit::Over(h)) => self.over_click(win, h),
            Some(Hit::Tab(i)) => {
                self.switch(win, i);
                self.drag = Drag::Tab(i, x, false);
                win.set_capture();
            }
            Some(Hit::Close(i)) => self.close_tab(win, i),
            Some(Hit::New) => {
                self.run(win, Cmd::NewTab);
            }
            Some(Hit::Profiles) => self.profile_menu(win),
            Some(Hit::Divider(_)) => {
                if let Some(d) = self.model.divider_at(x, y) {
                    self.drag = Drag::Divider(d);
                    win.set_capture();
                }
            }
            Some(Hit::Grid(id)) => {
                self.focus_pane(win, id);
                self.press_in(win, m, id, x, y);
            }
            Some(Hit::Back(id)) => {
                if let Some(p) = self.model.pane_of_mut(id) {
                    p.offset = 0;
                }
                self.model.hover = None;
                win.invalidate();
            }
            Some(Hit::Bar(id)) => {
                self.focus_pane(win, id);
                self.drag = Drag::Bar(id);
                win.set_capture();
                self.bar_to(win, id, y);
            }
            // Caption buttons arrive as non-client messages.
            Some(Hit::Minimize | Hit::Maximize | Hit::CloseWindow) | None => {}
        }
    }

    fn press_in(&mut self, win: Win, m: &Msg, id: usize, x: f32, y: f32) {
        if self.report(id, MouseEvent::Down(0), x, y) {
            self.drag = Drag::Report(id, 0);
            win.set_capture();
            return;
        }
        let Some(at) = self.model.cell_at(id, x, y) else {
            return;
        };
        let mods = Self::mods();
        let Some(p) = self.model.pane_of_mut(id) else {
            return;
        };
        p.marking = false;
        if mods.ctrl
            && let Some((_, _, uri)) = find::link(&p.term, at)
        {
            self.drag = Drag::Link(uri);
            return;
        }
        // The third click takes the line.
        let third = self.doubled.take().is_some_and(|(t, p)| {
            let (px, py) = m.point();
            t.elapsed() < Duration::from_millis(500) && (p.0 - px).abs() < 4 && (p.1 - py).abs() < 4
        });
        if third {
            p.selection = find::line(&p.term, at).map(|(from, to)| Select {
                from,
                to,
                block: false,
            });
        } else if let (true, Some(s)) = (mods.shift, &mut p.selection) {
            s.to = at;
        } else {
            p.selection = Some(Select {
                from: at,
                to: at,
                block: mods.alt,
            });
        }
        if !third {
            self.drag = Drag::Select(id, (x, y));
            win.set_capture();
        }
        self.copy_selected(win, third);
        win.invalidate();
    }

    /// Copies what was just selected, when the user likes that.
    fn copy_selected(&mut self, win: Win, done: bool) {
        if done
            && self.model.cfg.copy_on_select
            && let Some(t) = self.model.pane().and_then(|p| p.selected())
        {
            let _ = crow_win32::clipboard::set_text(win, &t);
        }
    }

    fn moved(&mut self, win: Win, m: &Msg) {
        if !self.tracking {
            win.track_mouse_leave();
            self.tracking = true;
        }
        self.model.size = self.size(win);
        let (x, y) = Self::point(win, m);
        match &mut self.drag {
            Drag::Select(id, at) => {
                let id = *id;
                *at = (x, y);
                self.select_to(win, id, x, y);
                // Past the edge it goes on by itself.
                let out = self
                    .model
                    .place_of(id)
                    .is_some_and(|r| y < r.y || y > r.bottom());
                if out {
                    win.set_timer(TIMER_DRAG, DRAG_MS);
                }
            }
            Drag::Report(id, b) => {
                let (id, b) = (*id, *b);
                self.report(id, MouseEvent::Move(Some(b)), x, y);
            }
            Drag::Divider(d) => {
                let d = d.clone();
                if let Some(t) = self.model.tab_mut() {
                    t.root.drag(&d, x, y);
                }
                // Told to the programs once it settles.
                win.set_timer(TIMER_FIT, FIT_MS);
                win.invalidate();
            }
            Drag::Tab(i, from, moving) => {
                if !*moving && (x - *from).abs() < 8.0 {
                    return;
                }
                *moving = true;
                let i = *i;
                let to = self.model.tab_at(x);
                if to != i {
                    self.model.move_tab(i, to);
                    self.drag = Drag::Tab(to, x, true);
                    win.invalidate();
                }
            }
            Drag::Link(_) => {}
            Drag::Bar(id) => {
                let id = *id;
                self.bar_to(win, id, y);
            }
            Drag::None => {
                let hit = self.model.hit(x, y);
                if hit != self.model.hover {
                    let bar = |h: Option<Hit>| !matches!(h, Some(Hit::Grid(_)) | None);
                    // Nothing looks different over another pane.
                    let seen = bar(hit) || bar(self.model.hover);
                    self.model.hover = hit;
                    if seen {
                        win.invalidate();
                    }
                }
                if let Some(Hit::Grid(id)) = hit {
                    self.report(id, MouseEvent::Move(None), x, y);
                }
                if msg::key_down(VK_CONTROL) || self.model.link.is_some() {
                    self.look_for_link(win, msg::key_down(VK_CONTROL));
                }
            }
        }
    }

    /// Scrolls a pane as far back as its bar was dragged.
    fn bar_to(&mut self, win: Win, id: usize, y: f32) {
        let Some(place) = self.model.place_of(id) else {
            return;
        };
        let Some(p) = self.model.pane_of_mut(id) else {
            return;
        };
        let back = p.term.back();
        let offset = model::offset_at(scroll_track(place), back, p.term.size().1, y);
        if offset != p.offset {
            p.offset = offset;
            win.invalidate();
        }
    }

    fn select_to(&mut self, win: Win, id: usize, x: f32, y: f32) {
        let Some(at) = self.model.cell_at(id, x, y) else {
            return;
        };
        if let Some(p) = self.model.pane_of_mut(id)
            && let Some(s) = &mut p.selection
            && s.to != at
        {
            s.to = at;
            win.invalidate();
        }
    }

    fn release(&mut self, win: Win, m: &Msg) {
        let (x, y) = Self::point(win, m);
        win.kill_timer(TIMER_DRAG);
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::None => return,
            Drag::Select(id, _) => {
                if let Some(p) = self.model.pane_of_mut(id)
                    && p.selection.is_some_and(|s| s.from == s.to)
                {
                    p.selection = None;
                }
                self.copy_selected(win, true);
                win.invalidate();
            }
            Drag::Report(id, b) => {
                self.report(id, MouseEvent::Up(b), x, y);
            }
            Drag::Link(uri) => {
                let same = self
                    .pane_at(x, y)
                    .and_then(|id| {
                        let at = self.model.cell_at(id, x, y)?;
                        find::link(&self.model.pane_of(id)?.term, at)
                    })
                    .is_some_and(|l| l.2 == uri);
                if same {
                    self.open_link(&uri);
                }
            }
            Drag::Divider(_) | Drag::Tab(..) | Drag::Bar(_) => {}
        }
        win.release_capture();
    }

    fn turned(&mut self, win: Win, m: &Msg) {
        let notches = m.wheel_delta() as f32 / 120.0;
        if let Over::Palette(p) = &mut self.model.over {
            p.wheel(notches < 0.0);
            win.invalidate();
            return;
        }
        if msg::key_down(VK_CONTROL) {
            self.set_zoom(win, self.model.zoom + notches.signum());
            return;
        }
        // In screen coordinates, unlike the others.
        let (sx, sy) = m.point();
        let (cx, cy) = win.screen_to_client(sx, sy);
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
        let Some(id) = self
            .pane_at(x, y)
            .or_else(|| self.model.pane().map(|p| p.id))
        else {
            return;
        };
        // Three lines each, or what Windows says; wheels that turn smoothly add up.
        let rows = self.model.pane_of(id).map_or(3, |p| p.term.size().1);
        let each = crow_win32::wheel::by(1.0, 3.0, rows as f32);
        self.wheel += notches * each;
        let lines = self.wheel.trunc();
        self.wheel -= lines;
        let (n, up) = (lines.abs() as usize, lines > 0.0);
        if n == 0 {
            return;
        }
        let told = {
            let wants = self
                .model
                .pane_of(id)
                .is_some_and(|p| p.term.modes.mouse != Mouse::Off);
            wants && {
                // Once for each notch.
                let times = (n as f32 / each).ceil() as usize;
                (0..times).all(|_| self.report(id, MouseEvent::Wheel(!up), x, y))
            }
        };
        let Some(p) = self.model.pane_of_mut(id).filter(|_| !told) else {
            return;
        };
        if p.term.alt_screen() && p.term.modes.alternate_scroll {
            // Full-screen programs scroll with the arrow keys.
            let seq: &[u8] = match (up, p.term.modes.app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            p.tell(&seq.repeat(n));
        } else if p.scroll(if up { n as isize } else { -(n as isize) }) {
            win.invalidate();
        }
    }

    // --- Programs that Windows hands over -----------------------------------------------------

    fn take_handed(&mut self, win: Win) {
        loop {
            let next = self.inbox.lock().ok().and_then(|mut q| q.pop_front());
            let Some(h) = next else { return };
            self.open(win, What::Handed(h), None);
            if win.hwnd().is_minimized() {
                win.post(WM_SYSCOMMAND, SC_RESTORE, 0);
            }
            if std::env::var_os("CROWSHELL_TEST_MONITOR").is_none() {
                win.hwnd().activate();
            }
        }
    }

    // --- Sliding down -------------------------------------------------------------------------

    /// Where it is when it is down: the upper part of the display the mouse is on.
    /// The next window is where this one is, and as large.
    fn keep_place(&self, win: Win) {
        if !self.model.quake && self.model.snapshot.is_none() {
            crow_ui::place::keep(win, crate::CLASS);
        }
    }

    fn quake_place() -> Option<PxRect> {
        let (x, y) = monitor::cursor().unwrap_or((0, 0));
        let work = monitor::containing(x, y)?.work;
        Some(PxRect {
            bottom: work.top + work.height() * 45 / 100,
            ..work
        })
    }

    fn toggle_quake(&mut self, win: Win) {
        let h = win.hwnd();
        let front = crow_win32::hwnd::foreground() == Some(h);
        if h.is_visible() && front {
            if let Some(r) = h.rect() {
                self.slide = Some((r, -SLIDE_STEPS));
                win.set_timer(TIMER_SLIDE, SLIDE_MS);
            }
            return;
        }
        let Some(r) = Self::quake_place() else { return };
        if h.is_visible() {
            win.show_and_activate();
            return;
        }
        self.slide = Some((r, SLIDE_STEPS));
        win.place(Self::slid(r, SLIDE_STEPS - 1), true);
        win.show_and_activate();
        win.set_timer(TIMER_SLIDE, SLIDE_MS);
    }

    /// Where it is so many steps before it is down.
    fn slid(r: PxRect, left: i32) -> PxRect {
        // Slower towards the end.
        let part = (left * left) as f32 / (SLIDE_STEPS * SLIDE_STEPS) as f32;
        let up = (r.height() as f32 * part) as i32;
        PxRect {
            top: r.top - up,
            bottom: r.bottom - up,
            ..r
        }
    }

    fn slide_on(&mut self, win: Win) {
        let Some((r, left)) = self.slide else {
            win.kill_timer(TIMER_SLIDE);
            return;
        };
        let next = if left > 0 { left - 1 } else { left + 1 };
        let up = match left > 0 {
            true => next,
            false => SLIDE_STEPS + left + 1,
        };
        win.place(Self::slid(r, up), true);
        if next == 0 {
            win.kill_timer(TIMER_SLIDE);
            self.slide = None;
            if left < 0 {
                win.hide();
                win.place(r, true);
            }
            return;
        }
        self.slide = Some((r, next));
    }

    // --- Messages -----------------------------------------------------------------------------

    fn create(&mut self, win: Win) {
        if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
            eprintln!("dark mode: {e}");
        }
        if self.model.snapshot.is_none() && !crow_ui::glass::dress(win) {
            self.model.opaque = true;
        }
        self.surface = Some(Surface::new(win, Backend::Software));
        // The title bar is ours: tabs and caption buttons in one row.
        if self.model.snapshot.is_none() {
            win.set_custom_caption();
            win.accept_files();
        }
        self.model.size = self.size(win);
        if std::mem::take(&mut self.reopen) {
            let s = Session::load();
            self.model.reopen(win, &s);
        }
        for what in std::mem::take(&mut self.start) {
            self.model.open_tab(win, what, None);
        }
        if self.model.tabs.is_empty() {
            let usual = self.model.usual();
            self.model.open_tab(win, What::Profile(usual), None);
        }
        self.refresh(win);
        if let Some(q) = std::env::var_os("CROWSHELL_SNAPSHOT_OVER")
            && self.model.snapshot.is_some()
        {
            self.pose(win, &q.to_string_lossy());
        }
        if self.model.snapshot.is_some() {
            let ms = std::env::var("CROWSHELL_SNAPSHOT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(2500);
            win.set_timer(TIMER_SNAPSHOT, ms);
            if std::env::var_os("CROWSHELL_SNAPSHOT_RESIZE").is_some() {
                win.set_timer(TIMER_RESIZE, ms * 2 / 3);
            }
        }
        if self.maximize {
            win.post(WM_SYSCOMMAND, SC_MAXIMIZE, 0);
        }
    }

    /// Writes down the tabs, to open them again, when that is wanted.
    fn keep_tabs(&self) {
        if self.keeps && self.model.cfg.restore {
            self.model.session().save();
        }
    }

    /// `CROWSHELL_SNAPSHOT_OVER=palette|find:text|name|ask|split|tabs|mark|do:words`: what a
    /// snapshot shows (`mark`: mark mode, two lines up and to their start selected with Shift;
    /// `do:`, the palette's command with these words, run once the command has run).
    fn pose(&mut self, win: Win, what: &str) {
        for what in what.split(',') {
            match what.split_once(':').unwrap_or((what, "")) {
                ("palette", q) => {
                    let mut p = Palette::new(cmds::all(&self.model.profiles));
                    p.field.set(q);
                    p.search();
                    self.model.over = Over::Palette(p);
                }
                ("find", q) => {
                    self.find(win);
                    if let Over::Find(f) = &mut self.model.over {
                        f.field.set(q);
                    }
                }
                ("name", _) => {
                    self.run(win, Cmd::Rename);
                }
                ("ask", _) => {
                    self.model.over = Over::Ask("first line\nsecond\nthird".into(), 3);
                }
                ("split", _) => {
                    self.model.split(win, true, What::Profile(1), None);
                    self.model.split(win, false, What::Profile(1), None);
                }
                ("tabs", _) => {
                    self.run(win, Cmd::Open(1));
                    self.run(win, Cmd::Color(Some(3)));
                    if let Some(t) = self.model.tab_mut() {
                        t.name = Some("My tab".into());
                    }
                    self.switch(win, 0);
                }
                ("full", _) => self.model.fullscreen = true,
                // Once the command has run (`take_snapshot`).
                ("mark" | "do", _) => {}
                _ => {}
            }
        }
    }

    fn take_snapshot(&mut self, win: Win) {
        win.kill_timer(TIMER_SNAPSHOT);
        // What came since.
        for id in self.pane_ids() {
            self.model.on_output(id);
        }
        if matches!(self.model.over, Over::Find(_)) {
            self.model.search();
        }
        let over = std::env::var("CROWSHELL_SNAPSHOT_OVER").unwrap_or_default();
        // `do:words`: the palette's first command with those words, once the command has run.
        for words in over.split(',').filter_map(|w| w.strip_prefix("do:")) {
            let all = cmds::all(&self.model.profiles);
            if let Some(&i) = cmds::matching(&all, words).first() {
                self.run(win, all[i].0);
            }
        }
        if over.split(',').any(|w| w == "mark") {
            self.run(win, Cmd::Mark);
            let shift = Mods {
                shift: true,
                alt: false,
                ctrl: false,
            };
            for vk in [VK_UP.0, VK_UP.0, VK_HOME.0] {
                self.mark_key(win, vk, shift);
            }
        }
        if let Some(path) = self.model.snapshot.clone() {
            let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(dpi::system_dpi);
            let size = self.snap_size;
            let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
            self.model.scale = d as f32 / 96.0;
            let model = &mut self.model;
            match self.renderer.snapshot(w, h, d, &path, |c| {
                model.draw(c, Rect::new(0.0, 0.0, size.0, size.1))
            }) {
                Ok(()) => println!("terminal snapshot {path}"),
                Err(e) => eprintln!("snapshot failed: {e}"),
            }
        }
        win.close();
    }

    fn pane_ids(&self) -> Vec<usize> {
        let tabs = self.model.tabs.iter();
        tabs.flat_map(|t| t.panes.iter().map(|p| p.id)).collect()
    }

    fn set_blink(&mut self, win: Win) {
        self.model.dark = false;
        win.kill_timer(TIMER_BLINK);
        if self.model.cfg.blink && self.model.focused {
            win.set_timer(TIMER_BLINK, BLINK_MS);
        }
    }

    /// Draws the cursor's line again.
    fn redraw_cursor(&self, win: Win) {
        let Some(p) = self.model.pane() else { return };
        let Some(place) = self.model.place_of(p.id) else {
            return;
        };
        let (_, oy) = crate::model::grid_origin(place);
        let h = p.fonts.cell_h;
        let y = oy + p.term.cursor.0 as f32 * h;
        self.invalidate(win, Rect::new(place.x, y, place.w, h));
    }

    fn on_timer(&mut self, win: Win, id: usize) -> bool {
        match id {
            TIMER_OUTPUT => {
                win.kill_timer(TIMER_OUTPUT);
                self.waiting = false;
                self.read_at = Some(Instant::now());
                for id in self.pane_ids() {
                    self.output(win, id);
                }
            }
            TIMER_FIT => {
                win.kill_timer(TIMER_FIT);
                self.fit(win);
            }
            TIMER_SETTLED => {
                win.kill_timer(TIMER_SETTLED);
                for p in self.model.panes_mut() {
                    p.term.settling = false;
                }
            }
            TIMER_SYNC => {
                win.kill_timer(TIMER_SYNC);
                for p in self.model.panes_mut() {
                    // Waited for long enough: the next output shows it, too.
                    if p.sync.is_some() {
                        p.term.modes.sync = false;
                        p.sync = None;
                        p.term.take_changed();
                    }
                }
                self.refresh(win);
            }
            TIMER_FLASH => {
                win.kill_timer(TIMER_FLASH);
                for p in self.model.panes_mut() {
                    p.flash = None;
                }
                win.invalidate();
            }
            TIMER_BLINK => {
                let still = self
                    .model
                    .pane()
                    .is_some_and(|p| p.term.modes.blink == Some(false));
                self.model.dark = !self.model.dark && !still;
                self.redraw_cursor(win);
            }
            TIMER_DRAG => {
                let Drag::Select(id, (x, y)) = self.drag else {
                    win.kill_timer(TIMER_DRAG);
                    return true;
                };
                let Some(r) = self.model.place_of(id) else {
                    return true;
                };
                let by = match y {
                    y if y < r.y => 1,
                    y if y > r.bottom() => -1,
                    _ => {
                        win.kill_timer(TIMER_DRAG);
                        return true;
                    }
                };
                if let Some(p) = self.model.pane_of_mut(id)
                    && p.scroll(by)
                {
                    win.invalidate();
                }
                self.select_to(win, id, x, y);
            }
            TIMER_SLIDE => self.slide_on(win),
            // CROWSHELL_SNAPSHOT_RESIZE=700x420: the window changes size while the program
            // runs.
            TIMER_RESIZE => {
                win.kill_timer(TIMER_RESIZE);
                let to = std::env::var("CROWSHELL_SNAPSHOT_RESIZE").ok();
                let to = to.as_deref().and_then(|t| t.split_once('x'));
                if let Some((w, h)) = to
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                {
                    self.snap_size = (w, h);
                    self.fit(win);
                }
            }
            TIMER_SNAPSHOT => self.take_snapshot(win),
            _ => return false,
        }
        true
    }

    /// The settings changed.
    fn reload(&mut self, win: Win) {
        self.model.opaque = !crow_ui::glass::dress(win);
        self.model.cfg = Terminal::load();
        self.model.relook();
        self.settle_later(win);
        self.set_blink(win);
        win.invalidate();
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.reload(win);
                Some(0)
            }
            id if id == self.toggle && id != 0 => {
                self.toggle_quake(win);
                Some(0)
            }
            WM_CREATE => {
                self.create(win);
                Some(0)
            }
            MSG_PTY => {
                // Read later, it is not announced again until then.
                if self.waiting {
                    return Some(0);
                }
                let frame = Duration::from_millis(u64::from(FRAME_MS));
                if self.read_at.is_some_and(|t| t.elapsed() < frame) {
                    self.waiting = true;
                    win.set_timer(TIMER_OUTPUT, FRAME_MS);
                    return Some(0);
                }
                self.read_at = Some(Instant::now());
                self.output(win, m.wparam);
                Some(0)
            }
            MSG_HANDED => {
                self.take_handed(win);
                Some(0)
            }
            WM_TIMER => self.on_timer(win, m.wparam).then_some(0),
            WM_NCHITTEST if self.model.snapshot.is_none() => self.hit_test(win, &m),
            WM_NCMOUSEMOVE => {
                let h = caption_hit(m.wparam as isize);
                if h.is_some() {
                    win.track_mouse_leave_nonclient();
                }
                if h != self.model.hover {
                    self.model.hover = h;
                    win.invalidate();
                }
                h.map(|_| 0)
            }
            WM_NCMOUSELEAVE => {
                if matches!(
                    self.model.hover,
                    Some(Hit::Minimize | Hit::Maximize | Hit::CloseWindow)
                ) {
                    self.model.hover = None;
                    win.invalidate();
                }
                Some(0)
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => caption_hit(m.wparam as isize).map(|_| 0),
            WM_NCLBUTTONUP => match caption_hit(m.wparam as isize) {
                Some(Hit::Minimize) => {
                    win.post(WM_SYSCOMMAND, SC_MINIMIZE, 0);
                    Some(0)
                }
                Some(Hit::Maximize) => {
                    let cmd = if win.hwnd().is_maximized() {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    };
                    win.post(WM_SYSCOMMAND, cmd, 0);
                    Some(0)
                }
                Some(_) => {
                    win.close();
                    Some(0)
                }
                None => None,
            },
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_SIZE if m.wparam == SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
                Some(0)
            }
            WM_SIZE => {
                // Told to the program once the size settles: each size makes it paint its
                // whole screen again, and what is on its way for the last one is wrong.
                win.set_timer(TIMER_FIT, FIT_MS);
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
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.model.focused = m.id == WM_SETFOCUS;
                self.tell_focus(self.model.focused);
                self.set_blink(win);
                if self.model.link.take().is_some() {
                    cursor::set(Cursor::Arrow);
                }
                win.invalidate();
                None
            }
            WM_KEYDOWN => self.key_down(win, &m).then_some(0),
            WM_KEYUP => {
                self.key_up(win, &m);
                Some(0)
            }
            // Alt with other keys goes to the shell; Alt+F4 and Alt+Space stay Windows'.
            WM_SYSKEYDOWN => {
                let done = self.key_down(win, &m);
                (done || m.vkey() == VK_MENU.0).then_some(0)
            }
            WM_SYSKEYUP => self.key_up(win, &m).then_some(0),
            WM_CHAR => {
                self.on_char(win, m.wparam as u16, false);
                Some(0)
            }
            WM_SYSCHAR => {
                let unit = m.wparam as u16;
                if unit == u16::from(b' ') {
                    return None; // the window menu
                }
                self.on_char(win, unit, true);
                Some(0)
            }
            WM_IME_STARTCOMPOSITION => {
                if let Some(p) = self.model.pane()
                    && let Some(place) = self.model.place_of(p.id)
                {
                    let (ox, oy) = crate::model::grid_origin(place);
                    let (r, c) = p.term.cursor;
                    let x = ox + c as f32 * p.fonts.cell_w;
                    let y = oy + r as f32 * p.fonts.cell_h;
                    let d = win.dpi();
                    crow_win32::ime::place(win, dpi::to_px(x, d), dpi::to_px(y, d));
                }
                None
            }
            WM_SETCURSOR if m.over_client() => {
                let c = match self.model.hover {
                    Some(Hit::Grid(id)) => match self.model.pane_of(id) {
                        _ if self.model.link.is_some() => Cursor::Hand,
                        // A program that takes the mouse has things to click.
                        Some(p) if p.term.modes.mouse != Mouse::Off => Cursor::Arrow,
                        _ => Cursor::Text,
                    },
                    Some(Hit::Divider(true)) => Cursor::Horizontal,
                    Some(Hit::Divider(false)) => Cursor::Vertical,
                    Some(Hit::Over(OverHit::Field)) => Cursor::Text,
                    _ => Cursor::Arrow,
                };
                cursor::set(c);
                Some(1)
            }
            WM_MOUSEMOVE => {
                self.moved(win, &m);
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                self.press(win, &m);
                Some(0)
            }
            WM_LBUTTONUP => {
                self.release(win, &m);
                Some(0)
            }
            WM_CAPTURECHANGED => {
                if !matches!(self.drag, Drag::Link(_)) {
                    self.drag = Drag::None;
                }
                None
            }
            WM_LBUTTONDBLCLK => {
                self.model.size = self.size(win);
                let (x, y) = Self::point(win, &m);
                match self.model.hit(x, y) {
                    Some(Hit::Grid(id)) => {
                        if self.report(id, MouseEvent::Down(0), x, y) {
                            self.drag = Drag::Report(id, 0);
                            win.set_capture();
                        } else if let Some(at) = self.model.cell_at(id, x, y) {
                            self.doubled = Some((Instant::now(), m.point()));
                            if let Some(p) = self.model.pane_of_mut(id) {
                                p.selection = find::word(&p.term, at).map(select);
                            }
                            self.copy_selected(win, true);
                            win.invalidate();
                        }
                    }
                    Some(Hit::Tab(_)) => {
                        self.run(win, Cmd::Rename);
                    }
                    None if y < TAB_H => {
                        self.run(win, Cmd::NewTab);
                    }
                    Some(_) => self.press(win, &m),
                    None => {}
                }
                Some(0)
            }
            WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                self.model.size = self.size(win);
                let (x, y) = Self::point(win, &m);
                let b = if m.id == WM_RBUTTONDOWN { 2 } else { 1 };
                if let Some(id) = self.pane_at(x, y) {
                    self.focus_pane(win, id);
                    if self.report(id, MouseEvent::Down(b), x, y) {
                        self.drag = Drag::Report(id, b);
                        win.set_capture();
                    }
                }
                Some(0)
            }
            WM_RBUTTONUP | WM_MBUTTONUP => {
                self.model.size = self.size(win);
                if matches!(self.drag, Drag::Report(..)) {
                    self.release(win, &m);
                    return Some(0);
                }
                let (x, y) = Self::point(win, &m);
                let (px, py) = m.point();
                let at = win.client_to_screen(px, py);
                match (m.id, self.model.hit(x, y)) {
                    (WM_RBUTTONUP, Some(Hit::Grid(_))) => {
                        if self.model.cfg.right_click == RightClick::Menu {
                            self.text_menu(win, at);
                        } else if !self.copy(win) {
                            self.paste(win);
                        }
                    }
                    (WM_RBUTTONUP, Some(Hit::Tab(i) | Hit::Close(i))) => {
                        self.switch(win, i);
                        self.tab_menu(win, at);
                    }
                    (WM_MBUTTONUP, Some(Hit::Tab(i) | Hit::Close(i))) => self.close_tab(win, i),
                    _ => {}
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                self.model.size = self.size(win);
                self.turned(win, &m);
                Some(0)
            }
            WM_DROPFILES => {
                let files = m.dropped_files();
                let wsl = self
                    .model
                    .pane()
                    .and_then(|p| p.profile)
                    .and_then(|i| self.model.profiles.get(i))
                    .is_some_and(|p| p.command.starts_with("wsl.exe"));
                let text = dropped(&files, wsl);
                self.paste_text(win, &text);
                win.hwnd().activate();
                Some(0)
            }
            menu::PICKED => {
                let c = m.wparam.checked_sub(1).and_then(|i| self.picks.get(i));
                if let Some(c) = c.copied() {
                    self.run(win, c);
                }
                Some(0)
            }
            // Windows goes: it destroys no windows before.
            WM_ENDSESSION if m.wparam != 0 => {
                self.keep_place(win);
                self.keep_tabs();
                Some(0)
            }
            WM_CLOSE => {
                self.keep_place(win);
                None
            }
            WM_DESTROY => {
                self.keep_tabs();
                self.server = None;
                self.model.tabs.clear();
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn select((from, to): (At, At)) -> Select {
    Select {
        from,
        to,
        block: false,
    }
}

/// A folder of Windows' ("C:\\x", "\\\\server\\share"), not one inside WSL ("/home").
fn windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || p.starts_with("\\\\")
}

/// The paths of files that were dropped, as they are typed.
fn dropped(files: &[std::path::PathBuf], wsl: bool) -> String {
    let text = files.iter().map(|f| {
        let mut f = f.to_string_lossy().into_owned();
        if wsl && f.as_bytes().get(1) == Some(&b':') {
            let drive = f[..1].to_ascii_lowercase();
            f = format!("/mnt/{drive}{}", f[2..].replace('\\', "/"));
        }
        match f.contains(|c: char| !c.is_alphanumeric() && !"\\/:.-_~".contains(c)) {
            true => format!("\"{f}\""),
            false => f,
        }
    });
    text.collect::<Vec<_>>().join(" ")
}

/// The caption button a non-client hit code stands for.
fn caption_hit(code: isize) -> Option<Hit> {
    match code {
        HTMINBUTTON => Some(Hit::Minimize),
        HTMAXBUTTON => Some(Hit::Maximize),
        HTCLOSE => Some(Hit::CloseWindow),
        _ => None,
    }
}

fn create_menu() -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    use crow_win32::WindowKind;
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Terminal menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(menu::Menu::new(mailbox.clone())?))?;
    Ok((window, class, mailbox))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_windows_are_told_from_others() {
        assert!(windows_path("C:\\Users"));
        assert!(windows_path("d:"));
        assert!(windows_path("\\\\server\\share"));
        assert!(!windows_path("/home/me"));
        assert!(!windows_path("~"));
        assert!(!windows_path(""));
    }

    #[test]
    fn dropped_files_are_typed() {
        let f = |s: &str| std::path::PathBuf::from(s);
        assert_eq!(
            dropped(&[f(r"C:\a.txt"), f(r"C:\a b\c")], false),
            r#"C:\a.txt "C:\a b\c""#
        );
        assert_eq!(dropped(&[f(r"C:\a b\c")], true), "\"/mnt/c/a b/c\"");
    }

    #[test]
    fn it_slides_down() {
        let r = PxRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 400,
        };
        assert_eq!(App::slid(r, 0), r);
        assert_eq!(App::slid(r, SLIDE_STEPS).top, -400);
    }
}
