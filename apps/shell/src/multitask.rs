//! Several desktops, as the user sees them, while Explorer is not there to have its own: the
//! keys (Win+Ctrl+D, Win+Ctrl+Left and Right, with Shift to take the window in front along,
//! Win+Ctrl+F4; Win+Ctrl+Alt+Home brings every window here), what the dock, Alt+Tab and Task
//! View show of them, and that no window is left hidden when the dock goes. How windows are
//! put away is in [`crate::desktops`].

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crow_ui::menu::{self, Entry};
use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::toplevel::{self, Eligibility};
use crow_win32::winevent::{self, WinEvent};
use crow_win32::{Hwnd, Msg, Win, monitor, otherwin, process};

use crate::desktops::{self, Desktops, Group, Who, World};
use crate::taskview::Card;
use crate::{App, osd, taskview};

/// A window on another desktop is to come forward (`wparam`).
const GO: u32 = crow_win32::msg::WM_APP + 240;
/// From Task View: go to desktop `wparam`, make one, close one, call one by the name in
/// [`RENAMED`], put a window (`wparam`) on one (`lparam`), on all of them, and its menu.
pub const DESK: u32 = crow_win32::msg::WM_APP + 241;
pub const DESK_NEW: u32 = crow_win32::msg::WM_APP + 242;
pub const DESK_CLOSE: u32 = crow_win32::msg::WM_APP + 243;
pub const DESK_RENAME: u32 = crow_win32::msg::WM_APP + 244;
pub const DESK_SEND: u32 = crow_win32::msg::WM_APP + 245;
pub const DESK_STICK: u32 = crow_win32::msg::WM_APP + 246;
pub const DESK_MENU: u32 = crow_win32::msg::WM_APP + 247;

/// One-shot: looks whether windows are hidden and shown as they should be.
pub const TIMER_SETTLE: usize = 81;
const SETTLE_MS: u32 = 700;
/// What windows do this soon after is our own doing.
const DUST: Duration = Duration::from_millis(650);

const KEY_NEW: i32 = 140;
const KEY_LEFT: i32 = 141;
const KEY_RIGHT: i32 = 142;
const KEY_CLOSE: i32 = 143;
const KEY_TAKE_LEFT: i32 = 144;
const KEY_TAKE_RIGHT: i32 = 145;
const KEY_ALL_HERE: i32 = 146;

const MI_STICK: usize = 6000;
const MI_STICK_APP: usize = 6001;
const MI_CLOSE: usize = 6002;
/// Put it on desktop `MI_SEND + index`.
const MI_SEND: usize = 6010;
const MI_END: usize = MI_SEND + desktops::MOST;

const GLYPH: char = '\u{E7C4}';

thread_local! {
    /// The dock, and the windows on other desktops, for [`bring`].
    static DOCK: Cell<Option<Win>> = const { Cell::new(None) };
    static AWAY: RefCell<HashSet<Hwnd>> = RefCell::new(HashSet::new());
    /// What Task View wants a desktop to be called.
    pub static RENAMED: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Brings a window forward, from another desktop too. False when Windows refused.
pub fn bring(h: Hwnd) -> bool {
    match DOCK.get() {
        Some(dock) if AWAY.with_borrow(|a| a.contains(&h)) => {
            dock.post(GO, h.to_param(), 0);
            true
        }
        _ => h.activate(),
    }
}

/// The dock's window, once it runs.
pub fn dock() -> Option<Win> {
    DOCK.get()
}

#[derive(Default)]
pub struct Multitask {
    desks: Desktops,
    on: bool,
    keys: Vec<HotKey>,
    /// When the desktop was changed, and the window that was to be in front then.
    switched: Option<Instant>,
    front: Option<Hwnd>,
    /// The window Task View's menu is about.
    menu_for: Option<Hwnd>,
}

impl Multitask {
    /// The window is on another desktop.
    pub fn is_away(&self, h: Hwnd) -> bool {
        self.desks.is_away(h)
    }
}

fn local(name: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(dir.join("CrowShell").join(name))
}

/// Writes a file so that it is never half written; no file for an empty one.
fn keep(name: &str, text: &str) -> bool {
    let Some(f) = local(name) else { return false };
    if text.is_empty() {
        return match std::fs::remove_file(&f) {
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            Ok(()) => true,
        };
    }
    let tmp = f.with_extension("tmp");
    let kept = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &f));
    if let Err(e) = &kept {
        eprintln!("{name} not kept: {e}");
    }
    kept.is_ok()
}

/// The windows that are hidden, while some are.
const LEDGER: &str = "hidden-windows";
/// What the desktops are called.
const NAMES: &str = "desktops";

/// The screen itself.
struct Real;

/// The program a window belongs to, lowercase.
fn app_of(h: Hwnd) -> String {
    h.process_id()
        .and_then(|p| process::image_path(p).ok())
        .unwrap_or_default()
        .to_lowercase()
}

impl World for Real {
    fn here(&self) -> Vec<Group> {
        let me = process::current_pid();
        let visible: Vec<(Hwnd, Hwnd, bool)> = toplevel::enumerate()
            .into_iter()
            .filter(|h| h.is_visible() && !crow_win32::dwm::is_cloaked(*h))
            .filter(|h| h.process_id().is_some_and(|p| p != me))
            .map(|h| {
                let listed = toplevel::eligibility(h) == Eligibility::Listed;
                (h, otherwin::root_owner(h), listed)
            })
            .collect();
        let mut taken = HashSet::new();
        let mut groups = Vec::new();
        for &(main, root, _) in visible.iter().filter(|v| v.2) {
            // What belongs to the same window goes with the first that is listed.
            let owned: Vec<Hwnd> = visible
                .iter()
                .filter(|(h, r, listed)| !listed && *r == root && taken.insert(*h))
                .map(|v| v.0)
                .filter(|h| !otherwin::is_passing(*h))
                .collect();
            let all = || owned.iter().chain([&main]);
            if main.is_hung() || all().any(|h| monitor::fullscreen_monitor(*h).is_some()) {
                continue;
            }
            groups.push(Group {
                main,
                owned,
                minimized: main.is_minimized(),
                app: app_of(main),
            });
        }
        groups
    }

    fn who(&self, hwnd: Hwnd) -> Option<Who> {
        let pid = hwnd.process_id().filter(|_| hwnd.is_window())?;
        Some(Who {
            hwnd,
            pid,
            // Windows that don't say have refused to be hidden as well.
            started: process::started(pid).unwrap_or(0),
            class: hwnd.class_name(),
        })
    }

    fn is_visible(&self, h: Hwnd) -> bool {
        h.is_visible()
    }

    fn is_minimized(&self, h: Hwnd) -> bool {
        h.is_minimized()
    }

    fn is_hung(&self, h: Hwnd) -> bool {
        h.is_hung()
    }

    fn hide(&mut self, h: Hwnd) -> bool {
        otherwin::hide(h)
    }

    fn show(&mut self, h: Hwnd) {
        if !otherwin::show_again(h) {
            h.restore_behind();
        }
    }

    fn keep(&mut self, ledger: &str) -> bool {
        keep(LEDGER, ledger)
    }
}

/// Shows the windows that a dock which is gone left hidden. Not while one runs.
pub fn rescue() -> usize {
    let Some(text) = local(LEDGER).and_then(|f| std::fs::read_to_string(f).ok()) else {
        return 0;
    };
    let n = desktops::rescue(&mut Real, &text);
    if n > 0 {
        eprintln!("shown again: {n} windows of other desktops");
    }
    n
}

impl App {
    /// Has the desktops, or not: by the settings, and only without Explorer.
    pub(crate) fn apply_multitask(&mut self, win: Win) {
        if self.measure.is_some() {
            return;
        }
        DOCK.set(Some(win));
        let on = self.settings.desktops && !self.explorer;
        self.multitask.desks.sticky_apps = self
            .settings
            .desktops_everywhere
            .iter()
            .map(|p| p.to_lowercase())
            .collect();
        if self.dock.apps.everywhere != self.settings.desktops_in_dock {
            self.dock.apps.everywhere = self.settings.desktops_in_dock;
            self.refresh_apps(win);
            self.place(win);
        }
        if on == self.multitask.on {
            return;
        }
        self.multitask.on = on;
        self.multitask.keys.clear();
        if !on {
            let had = !self.multitask.desks.gather(&mut Real).is_empty();
            self.windows_moved(win);
            if had {
                self.say_desktop(win, "One desktop", "Every window is here");
            }
            return;
        }
        let names = local(NAMES).and_then(|f| std::fs::read_to_string(f).ok());
        if let Some(names) = names {
            self.multitask.desks.restore_names(&names);
        }
        let ctrl = Mods {
            ctrl: true,
            win: true,
            ..Default::default()
        };
        let shift = Mods {
            shift: true,
            ..ctrl
        };
        let alt = Mods { alt: true, ..ctrl };
        for (id, mods, key) in [
            (KEY_NEW, ctrl, 0x44),
            (KEY_LEFT, ctrl, 0x25),
            (KEY_RIGHT, ctrl, 0x27),
            (KEY_CLOSE, ctrl, 0x73),
            (KEY_TAKE_LEFT, shift, 0x25),
            (KEY_TAKE_RIGHT, shift, 0x27),
            (KEY_ALL_HERE, alt, 0x24),
        ] {
            match HotKey::register(win, id, mods, key) {
                Ok(k) => self.multitask.keys.push(k),
                Err(e) => eprintln!("a key for desktops ({key:#x}) is taken: {e}"),
            }
        }
    }

    /// The dock ends: every window is here.
    pub(crate) fn end_multitask(&mut self) {
        self.multitask.keys.clear();
        DOCK.set(None);
        self.multitask.desks.gather(&mut Real);
        // The requests are with the windows' programs now, also of those that take a while.
        if self.measure.is_none() {
            self.multitask.desks.settle(&mut Real);
        }
    }

    fn say_desktop(&self, win: Win, title: &str, detail: &str) {
        let notice = osd::Content::Notice(GLYPH, title.into(), detail.into());
        self.show_osd(win, notice);
    }

    /// Windows came from other desktops or went to them.
    fn windows_moved(&mut self, win: Win) {
        let away = self.multitask.desks.away();
        AWAY.with_borrow_mut(|a| a.clone_from(&away));
        self.multitask.switched = Some(Instant::now());
        win.kill_timer(TIMER_SETTLE);
        win.set_timer(TIMER_SETTLE, SETTLE_MS);
        if self.dock.list.set_elsewhere(away) {
            self.hide_preview(win);
            self.running = None; // they were not started just now
            self.refresh_apps(win);
            self.place(win);
        }
    }

    fn save_desktops(&self) {
        let names = self.multitask.desks.names();
        keep(NAMES, &names);
    }

    fn go_to_desktop(&mut self, win: Win, to: usize, along: Option<Hwnd>, front: Option<Hwnd>) {
        if to == self.multitask.desks.current() || to >= self.multitask.desks.count() {
            if let Some(h) = front {
                h.activate();
            }
            return;
        }
        let Ok(came) = self.multitask.desks.switch(&mut Real, to, along) else {
            self.say_desktop(
                win,
                "Stayed on this desktop",
                "The list of hidden windows can't be saved",
            );
            return;
        };
        let used = |h: &Hwnd| self.dock.apps.last_used(*h);
        let last = came
            .iter()
            .copied()
            .filter(|h| !h.is_minimized())
            .max_by_key(used);
        let front = along.or(front).or(last);
        self.windows_moved(win);
        self.come_to_front(front);
        if self.taskview_open
            && let Some((w, _, _)) = &self.taskview
        {
            w.win().post(taskview::HIDE, 0, 0);
        }
        let desks = &self.multitask.desks;
        let which = format!("{} of {}", to + 1, desks.count());
        self.say_desktop(win, &desks.name(to), &which);
    }

    fn come_to_front(&mut self, front: Option<Hwnd>) {
        // Nothing there: the keyboard must not stay with a window that is hidden.
        let front = front.or_else(|| Hwnd::find_by_class("CrowShell.Desktop"));
        self.multitask.front = front;
        if let Some(h) = front {
            h.activate();
        }
    }

    /// The desktop beside the current one.
    fn beside(&self, right: bool) -> Option<usize> {
        let now = self.multitask.desks.current();
        match right {
            true => Some(now + 1).filter(|i| *i < self.multitask.desks.count()),
            false => now.checked_sub(1),
        }
    }

    fn new_desktop(&mut self, win: Win) {
        match self.multitask.desks.add() {
            Some(i) => {
                self.save_desktops();
                self.go_to_desktop(win, i, None, None);
            }
            None => {
                let most = format!("{} are as many as there can be", desktops::MOST);
                self.say_desktop(win, "No more desktops", &most);
            }
        }
    }

    fn close_desktop(&mut self, win: Win, i: usize) {
        let (now, count) = (self.multitask.desks.current(), self.multitask.desks.count());
        if count < 2 {
            return;
        }
        let came = self.multitask.desks.close(&mut Real, i);
        self.save_desktops();
        self.windows_moved(win);
        if i == now {
            let used = |h: &Hwnd| self.dock.apps.last_used(*h);
            let front = self.dock.list.foreground;
            let shown = came.into_iter().filter(|h| !h.is_minimized());
            let front = front.or_else(|| shown.max_by_key(used));
            if !self.taskview_open {
                self.come_to_front(front);
            }
            let name = self.multitask.desks.name(self.multitask.desks.current());
            self.say_desktop(win, &name, "The other one's windows are here too");
        }
        self.show_taskview_again(win);
    }

    /// Task View shows something that is not so any more.
    fn show_taskview_again(&mut self, win: Win) {
        if self.taskview_open {
            self.taskview_open = false;
            self.toggle_taskview(win);
        }
    }

    /// One of the keys; returns whether it was.
    pub(crate) fn multitask_key(&mut self, win: Win, id: usize) -> bool {
        let id = id as i32;
        if !(KEY_NEW..=KEY_ALL_HERE).contains(&id) {
            return false;
        }
        let front = crow_win32::hwnd::foreground();
        if id == KEY_ALL_HERE {
            self.multitask.desks.gather_here(&mut Real);
            self.windows_moved(win);
            self.say_desktop(win, "Every window is here", "From all desktops");
            self.show_taskview_again(win);
            return true;
        }
        // Not out of a game.
        if self.fullscreen.iter().any(|(h, _)| Some(*h) == front) {
            return true;
        }
        match id {
            KEY_NEW => self.new_desktop(win),
            KEY_CLOSE => self.close_desktop(win, self.multitask.desks.current()),
            KEY_LEFT | KEY_RIGHT => {
                if let Some(to) = self.beside(id == KEY_RIGHT) {
                    self.go_to_desktop(win, to, None, None);
                }
            }
            _ => {
                if let Some(to) = self.beside(id == KEY_TAKE_RIGHT) {
                    let me = Some(process::current_pid());
                    let along = front.filter(|h| h.process_id() != me);
                    self.go_to_desktop(win, to, along, None);
                }
            }
        }
        true
    }

    /// Windows that are away may be wanted: they show themselves, or come to the front.
    pub(crate) fn follow_desktops(&mut self, win: Win, events: &[WinEvent]) {
        if !self.multitask.on {
            return;
        }
        let dust = self.multitask.switched.is_some_and(|t| t.elapsed() < DUST);
        let mut moved = false;
        for e in events.iter().filter(|e| e.is_window_itself()) {
            let h = e.hwnd;
            match e.event {
                winevent::EVENT_OBJECT_DESTROY => {
                    if self.multitask.desks.gone(h) {
                        moved = true;
                    }
                }
                // What these say may be from before: the timer looks.
                _ if dust || !self.multitask.desks.is_away(h) => {}
                winevent::EVENT_SYSTEM_FOREGROUND => {
                    if crow_win32::hwnd::foreground() == Some(h)
                        && let Some(to) = self.multitask.desks.desk_of(h)
                    {
                        self.go_to_desktop(win, to, None, Some(h));
                        return;
                    }
                }
                winevent::EVENT_OBJECT_SHOW | winevent::EVENT_SYSTEM_MINIMIZEEND => {
                    moved |= self.multitask.desks.adopt(&mut Real, h);
                }
                _ => {}
            }
        }
        if moved {
            self.windows_moved(win);
        }
    }

    pub(crate) fn settle_desktops(&mut self, win: Win) {
        win.kill_timer(TIMER_SETTLE);
        if self.multitask.desks.settle(&mut Real) {
            self.windows_moved(win);
            return;
        }
        let front = crow_win32::hwnd::foreground();
        if front.is_none_or(|h| self.multitask.desks.is_away(h) || !h.is_visible())
            && let Some(h) = self.multitask.front.take()
        {
            h.activate();
        }
        self.multitask.front = None;
    }

    /// Alt+Tab's windows: those of this desktop, or of all of them.
    pub(crate) fn of_desktops(&self, windows: &mut Vec<Hwnd>) {
        let desks = &self.multitask.desks;
        windows.retain(|h| !desks.is_away(*h));
        if self.settings.desktops_in_switcher {
            windows.extend((0..desks.count()).flat_map(|i| desks.windows_of(i)));
        }
    }

    /// The desktops, for Task View's strip; none where there are none to have.
    pub(crate) fn desktop_cards(&self) -> Vec<Card> {
        let desks = &self.multitask.desks;
        if !self.multitask.on {
            return Vec::new();
        }
        let place = |h: Hwnd| Some((h, h.rect()?));
        (0..desks.count())
            .map(|i| {
                let current = i == desks.current();
                let mut windows: Vec<Hwnd> = match current {
                    true => self.dock.list.entries.iter().map(|e| e.hwnd).collect(),
                    false => desks.windows_of(i),
                };
                windows.sort_by_key(|h| core::cmp::Reverse(self.dock.apps.last_used(*h)));
                Card {
                    name: desks.name(i),
                    current,
                    windows: windows
                        .into_iter()
                        .filter(|h| !h.is_minimized())
                        .filter_map(place)
                        .collect(),
                }
            })
            .collect()
    }

    /// Those of Task View's windows that are on every desktop.
    pub(crate) fn on_every_desktop(&self, windows: &[Hwnd]) -> HashSet<Hwnd> {
        let desks = &self.multitask.desks;
        let all = windows.iter().copied();
        all.filter(|h| desks.is_sticky(*h, &app_of(*h))).collect()
    }

    /// A message of Task View's, or of something that brings a window forward; returns
    /// whether it was.
    pub(crate) fn multitask_message(&mut self, win: Win, m: &Msg) -> bool {
        let h = Hwnd::from_param(m.wparam);
        match m.id {
            GO => {
                if let Some((h, to)) = h.and_then(|h| Some((h, self.multitask.desks.desk_of(h)?))) {
                    if h.is_minimized() {
                        h.restore();
                    }
                    self.go_to_desktop(win, to, None, Some(h));
                }
            }
            DESK => {
                if m.wparam == self.multitask.desks.current()
                    && let Some((w, _, _)) = &self.taskview
                {
                    w.win().post(taskview::HIDE, 0, 0);
                }
                self.go_to_desktop(win, m.wparam, None, None);
            }
            DESK_NEW => {
                self.multitask.desks.add();
                self.save_desktops();
                self.show_taskview_again(win);
            }
            DESK_CLOSE => self.close_desktop(win, m.wparam),
            DESK_RENAME => {
                let name = RENAMED.take();
                self.multitask.desks.rename(m.wparam, &name);
                self.save_desktops();
                self.show_taskview_again(win);
            }
            DESK_SEND => {
                if let Some(h) = h {
                    self.send_to_desktop(win, h, m.lparam as usize);
                }
            }
            DESK_STICK => {
                if let Some(h) = h {
                    self.multitask.desks.toggle_sticky(h);
                    self.show_taskview_again(win);
                }
            }
            DESK_MENU => {
                if let Some(h) = h {
                    self.desktop_menu(win, h);
                }
            }
            _ => return false,
        }
        true
    }

    fn send_to_desktop(&mut self, win: Win, h: Hwnd, to: usize) {
        match self.multitask.desks.send(&mut Real, h, to) {
            Ok(()) => self.windows_moved(win),
            Err(desktops::NotKept) => eprintln!("not moved: the ledger can't be written"),
        }
        self.show_taskview_again(win);
    }

    /// The menu of a window in Task View.
    fn desktop_menu(&mut self, win: Win, h: Hwnd) {
        let (Some((w, _, mailbox)), Some(at)) = (&self.menu, monitor::cursor()) else {
            return;
        };
        let desks = &self.multitask.desks;
        let mut title = h.title();
        if title.chars().count() > 40 {
            title = title.chars().take(38).chain("…".chars()).collect();
        }
        let check = |id, glyph, label: &str, checked| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked,
            enabled: true,
        };
        let mut entries = vec![Entry::Header(title)];
        if self.multitask.on {
            let app = app_of(h);
            let window = desks.is_sticky(h, "");
            let all = desks.sticky_apps.contains(&app);
            entries.extend([
                check(MI_STICK, '\u{E718}', "On all desktops", window),
                check(MI_STICK_APP, '\u{E8FD}', "All windows of this app are", all),
                Entry::Sub {
                    glyph: GLYPH,
                    picture: None,
                    label: "Move to".into(),
                    entries: (0..desks.count())
                        .filter(|i| *i != desks.current())
                        .map(|i| check(MI_SEND + i, ' ', &desks.name(i), false))
                        .chain((desks.count() < desktops::MOST).then(|| {
                            check(MI_SEND + desks.count(), '\u{E710}', "New desktop", false)
                        }))
                        .collect(),
                },
                Entry::Separator,
            ]);
        }
        entries.push(Entry::Item {
            id: MI_CLOSE,
            glyph: '\u{E8BB}',
            label: "Close".into(),
            danger: true,
        });
        self.multitask.menu_for = Some(h);
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
    }

    /// Whether a picked item was one of that menu's, and then does it.
    pub(crate) fn desktop_pick(&mut self, win: Win, id: usize) -> bool {
        if !(MI_STICK..MI_END).contains(&id) {
            return false;
        }
        let Some(h) = self.multitask.menu_for.take().filter(|h| h.is_window()) else {
            return true;
        };
        match id {
            MI_STICK => {
                self.multitask.desks.toggle_sticky(h);
            }
            MI_STICK_APP => self.toggle_app_everywhere(win, &app_of(h)),
            MI_CLOSE => h.request_close(),
            _ => {
                let to = id - MI_SEND;
                if to == self.multitask.desks.count() {
                    self.multitask.desks.add();
                    self.save_desktops();
                }
                self.send_to_desktop(win, h, to);
                return true;
            }
        }
        self.show_taskview_again(win);
        true
    }

    /// Every window of a program is on every desktop, or no longer. Kept in the settings.
    fn toggle_app_everywhere(&mut self, win: Win, app: &str) {
        if app.is_empty() {
            return;
        }
        self.settings = crow_config::Settings::load();
        let all = &mut self.settings.desktops_everywhere;
        let before = all.len();
        all.retain(|p| p.to_lowercase() != app);
        if all.len() == before {
            all.push(app.to_string());
            // Those of its windows that are away come.
            let desks = &self.multitask.desks;
            let away: Vec<Hwnd> = (0..desks.count())
                .flat_map(|i| desks.windows_of(i))
                .filter(|h| app_of(*h) == app)
                .collect();
            let here = desks.current();
            for h in away {
                let _ = self.multitask.desks.send(&mut Real, h, here);
            }
            self.windows_moved(win);
        }
        if let Err(e) = self.settings.save() {
            eprintln!("settings not saved: {e}");
        }
        self.apply_multitask(win);
    }
}
