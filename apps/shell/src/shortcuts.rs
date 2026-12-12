//! Shortcuts of Windows that nobody answers without Explorer. Those with the Windows key and
//! one other come from the keyboard hook (`crow_win32::winkey`); those with Ctrl or Alt as
//! well are registered with Windows here, as any program may. What another program has
//! already is left to it.
//!
//! The hook hears nothing while a program that runs as an administrator is in front, so those
//! with the Windows key and one other are registered as well: where the hook takes one,
//! Windows never sees it.

use crow_ui::menu::Entry;
use crow_win32::display::{self, Project};
use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::{Hwnd, PxRect, Win, dwm, monitor};

use crate::{App, companion_path, osd, snap};

/// Hotkey ids: `… + n` for the app at place n.
const LAST_WINDOW: i32 = 3000;
const JUMP: i32 = 3010;
const AS_ADMIN: i32 = 3020;
const CALENDAR: i32 = 3030;
const MIC: i32 = 3031;
const HDR: i32 = 3032;
const KEYBOARD: i32 = 3033;
const COLORS: i32 = 3034;
const ACCESS: i32 = 3035;
const MAGNIFIER: i32 = 3036;
const SOUND: i32 = 3037;
const DOCK: i32 = 3038;
/// The keys some keyboards have for a program.
const MAIL: i32 = 3039;
const PLAYER: i32 = 3040;
const FILES: i32 = 3041;
const CALCULATOR: i32 = 3042;
const ALL: i32 = 3050;
/// Those that are the hook's: `… + the key`, and 256 with Shift.
const HOOKS: i32 = 3100;
const SHIFT: i32 = 256;
/// Their keys; those of a window that is moved are left out, since none of an
/// administrator's may be.
const KEYS: &[u8] = b"EIANXVQSRDMUPKBTGWCF0123456789\x09\xBE\xBA\x13\xBB\xBD\x6B\x6D";
const SHIFT_KEYS: &[u8] = b"STRMVC\x09";
/// VK_VOLUME_MUTE, _DOWN, _UP, by themselves.
const VOLUME_KEYS: std::ops::RangeInclusive<i32> = 0xAD..=0xAF;
/// Ctrl+Esc.
const START: i32 = HOOKS + 2 * SHIFT;

/// Menu items: how to use the displays.
const PROJECT: usize = 8000;

/// Whether a window that fills the screen may be a game, which has the Windows key for itself;
/// in a film or a page it is as always.
pub(crate) fn may_be_game(h: Hwnd) -> bool {
    !crow_win32::winkey::is_browser(h) && !h.class_name().starts_with("CrowShell.")
}

/// A keyboard's key for the browser: the one that links open in.
pub(crate) fn open_browser() {
    use crow_win32::{Error, defaults, handlers, shell};
    let r = crate::opening::later("the browser", || {
        let theirs = || {
            ["https", "http"]
                .into_iter()
                .find_map(defaults::default_app)?
                .1
        };
        let browser = handlers::chosen("http")
            .filter(|p| std::path::Path::new(p).is_file())
            .or_else(theirs);
        shell::open(&browser.ok_or_else(Error::empty)?)
    });
    if let Err(e) = r {
        crate::failed("the browser", &e);
    }
}

#[derive(Default)]
pub struct Shortcuts {
    keys: Vec<HotKey>,
    /// What Win+M minimized.
    minimized: Vec<Hwnd>,
}

fn projects() -> [(Project, char, &'static str); 4] {
    [
        (Project::First, '\u{E7F8}', "This screen only"),
        (Project::Duplicate, '\u{E8C8}', "Duplicate"),
        (Project::Extend, '\u{E740}', "Extend"),
        (Project::Second, '\u{E7F4}', "Second screen only"),
    ]
}

impl App {
    /// Registers the shortcuts where Explorer is not there for them, or gives them up.
    pub(crate) fn apply_shortcuts(&mut self, win: Win) {
        let want = !self.explorer && self.settings.win_key && self.measure.is_none();
        if !want {
            self.shortcuts.keys.clear();
            return;
        }
        if !self.shortcuts.keys.is_empty() {
            return;
        }
        let (c, a, s) = (
            Mods {
                ctrl: true,
                win: true,
                ..Default::default()
            },
            Mods {
                alt: true,
                win: true,
                ..Default::default()
            },
            Mods {
                ctrl: true,
                shift: true,
                win: true,
                ..Default::default()
            },
        );
        let mut all = vec![
            (CALENDAR, a, b'D'),
            (MIC, a, b'K'),
            (HDR, a, b'B'),
            (KEYBOARD, c, b'O'),
            (COLORS, c, b'C'),
            (ACCESS, c, b'N'),
            (MAGNIFIER, c, b'M'),
            (SOUND, c, b'V'),
            (DOCK, a, 0x0D), // Enter
            // VK_LAUNCH_MAIL, _MEDIA_SELECT, _APP1 ("My computer") and _APP2
            (MAIL, Mods::default(), 0xB4),
            (PLAYER, Mods::default(), 0xB5),
            (FILES, Mods::default(), 0xB6),
            (CALCULATOR, Mods::default(), 0xB7),
        ];
        for n in 0..10u8 {
            let key = b'0' + (n + 1) % 10;
            let n = i32::from(n);
            all.extend([
                (LAST_WINDOW + n, c, key),
                (JUMP + n, a, key),
                (AS_ADMIN + n, s, key),
            ]);
        }
        let w = Mods {
            win: true,
            ..Default::default()
        };
        let ws = Mods { shift: true, ..w };
        let hooks = KEYS.iter().map(|k| (HOOKS + i32::from(*k), w, *k));
        all.extend(hooks);
        let hooks = SHIFT_KEYS.iter();
        all.extend(hooks.map(|k| (HOOKS + SHIFT + i32::from(*k), ws, *k)));
        let ctrl = Mods {
            ctrl: true,
            ..Default::default()
        };
        all.push((START, ctrl, 0x1B));
        let volume = VOLUME_KEYS.map(|k| HotKey::register_repeating(win, HOOKS + k, k as u32));
        self.shortcuts.keys.extend(volume.flatten());
        for (id, mods, key) in all {
            match HotKey::register(win, id, mods, u32::from(key)) {
                Ok(k) => self.shortcuts.keys.push(k),
                Err(e) if crate::debug() => eprintln!("shortcut {id}: {e}"),
                Err(_) => {}
            }
        }
    }

    pub(crate) fn drop_shortcuts(&mut self) {
        self.shortcuts = Shortcuts::default();
    }

    /// Whether a hotkey was one of these; then does it.
    pub(crate) fn shortcut(&mut self, win: Win, id: usize) -> bool {
        let id = id as i32;
        if (HOOKS..=START).contains(&id) {
            self.unheard(win, id);
            return true;
        }
        if !(LAST_WINDOW..ALL).contains(&id) {
            return false;
        }
        let open = |target: &str| {
            if let Err(e) = crate::open_companion_args(target, "") {
                crate::failed(target, &e);
            }
        };
        match id {
            CALENDAR => self.toggle_calendar(win),
            MIC => self.toggle_microphone(win),
            HDR => self.toggle_hdr(win),
            KEYBOARD => match Hwnd::find_by_class("CrowShell.Osk") {
                Some(h) => h.request_close(),
                None => open("crowshell-osk.exe"),
            },
            COLORS => self.toggle_colors(win),
            ACCESS => open("crowshell-settings.exe accessibility"),
            MAGNIFIER => open("crowshell-magnifier.exe"),
            SOUND => self.toggle_quick(win),
            DOCK => open("crowshell-settings.exe dock"),
            MAIL => {
                if let Err(e) = crate::opening::open("mailto:") {
                    crate::failed("mailto:", &e);
                }
            }
            PLAYER => open("crowshell-player.exe"),
            FILES => open("crowshell-files.exe"),
            CALCULATOR => open("crowshell-calc.exe"),
            id if id >= AS_ADMIN => self.as_admin((id - AS_ADMIN) as usize),
            id if id >= JUMP => {
                let i = (id - JUMP) as usize;
                if i < self.layout(win).apps.len() {
                    self.reveal(win, 0);
                    self.jump_list(win, i);
                }
            }
            id => {
                // The window of it that was in front last.
                let app = self.dock.apps.items.get((id - LAST_WINDOW) as usize);
                if let Some(h) = app.and_then(|a| self.dock.apps.by_recency(a).first().copied()) {
                    h.activate();
                }
            }
        }
        true
    }

    /// A shortcut that the hook did not hear: does what it would have said, but not over a
    /// game, which has these keys for itself.
    fn unheard(&self, win: Win, id: i32) {
        use crow_win32::winkey::Action;
        if VOLUME_KEYS.contains(&(id - HOOKS)) {
            if let Some(a) = Action::for_media_key((id - HOOKS) as u32) {
                win.post(crate::NOTIFY_WINKEY, a.to_wparam(), 0);
            }
            return;
        }
        let front = crow_win32::hwnd::foreground();
        let game = front.filter(|h| self.fullscreen.iter().any(|(f, _)| f == h));
        if game.is_some_and(may_be_game) {
            return;
        }
        let action = match id {
            START => Some(Action::Launcher),
            _ => {
                let key = id - HOOKS;
                Action::for_shortcut((key % SHIFT) as u32, key >= SHIFT)
            }
        };
        if let Some(a) = action {
            win.post(crate::NOTIFY_WINKEY, a.to_wparam(), 0);
        }
    }

    /// Starts another instance of app `i` as an administrator (Windows asks).
    pub(crate) fn as_admin(&self, i: usize) {
        let app = self.dock.apps.items.get(i);
        if let Some(p) = app.and_then(|a| a.path.clone())
            && let Err(e) = crate::opening::run_as(&p, "")
        {
            crate::failed(&p, &e);
        }
    }

    /// Silences the microphone, or listens again.
    fn toggle_microphone(&mut self, win: Win) {
        let devices = crow_win32::sound::devices().unwrap_or_default();
        let mic = devices.iter().find(|d| !d.output && d.default);
        let Some((m, muted)) = mic.and_then(|m| Some((m, m.volume?.1))) else {
            return;
        };
        if let Err(e) = crow_win32::sound::set_mute(&m.id, !muted) {
            eprintln!("microphone: {e}");
            return;
        }
        let (glyph, title) = if muted {
            ('\u{E720}', "Microphone on")
        } else {
            ('\u{F781}', "Microphone muted")
        };
        let what = osd::Content::Notice(glyph, title.into(), m.name.clone());
        self.show_osd(win, what);
    }

    /// Turns the color filter chosen in Settings on or off.
    pub(crate) fn toggle_colors(&mut self, win: Win) {
        use crow_config::magnifier::{Filter, Magnifier};
        use crow_win32::magnify::{Command, tell};
        let mut m = Magnifier::load();
        m.filter_on = !m.filter_on;
        if let Err(e) = m.save() {
            eprintln!("color filter: {e}");
            return;
        }
        if !tell(Command::Reload)
            && m.filter_on
            && let Err(e) = crate::open_companion_args("crowshell-magnifier.exe --colors", "")
        {
            eprintln!("color filter: {e}");
        }
        let filter = Filter::ALL.iter().find(|f| f.0 == m.filter);
        let title = if m.filter_on {
            "Color filter on"
        } else {
            "Color filter off"
        };
        let name = filter.map_or("", |f| f.2).to_string();
        self.show_osd(win, osd::Content::Notice('\u{E790}', title.into(), name));
    }

    /// Win+P: how to use more than one display, in a menu.
    pub(crate) fn project_menu(&mut self, win: Win) {
        let now = display::project();
        let mut entries = vec![Entry::Header("Project".into())];
        for (i, (p, glyph, label)) in projects().into_iter().enumerate() {
            entries.push(Entry::Rich {
                id: PROJECT + i,
                glyph,
                picture: None,
                label: label.into(),
                checked: now == Some(p),
                enabled: true,
            });
        }
        let (w, h) = self.layout(win).size();
        self.reveal(win, 0);
        self.open_menu(win, crow_render::Rect::new(0.0, 0.0, w, h), entries);
    }

    pub(crate) fn project_pick(&mut self, id: usize) -> bool {
        let Some((p, _, _)) = id.checked_sub(PROJECT).and_then(|i| {
            let all = projects();
            all.get(i).copied()
        }) else {
            return false;
        };
        // It takes a while.
        let started = std::thread::Builder::new()
            .name("project".into())
            .spawn(move || {
                if let Err(e) = display::set_project(p) {
                    eprintln!("displays stay as they are: {e}");
                }
            });
        if let Err(e) = started {
            eprintln!("displays: {e}");
        }
        true
    }

    /// Win+M.
    pub(crate) fn minimize_for_later(&mut self) {
        let all = self.minimize_all();
        if !all.is_empty() {
            self.shortcuts.minimized = all;
        }
    }

    /// Win+Shift+M: what Win+M minimized comes back.
    pub(crate) fn bring_all_back(&mut self) {
        let all = core::mem::take(&mut self.shortcuts.minimized);
        let mut back = all
            .into_iter()
            .filter(|h| h.is_window() && h.is_minimized())
            .rev()
            .peekable();
        while let Some(h) = back.next() {
            if back.peek().is_some() {
                h.restore_behind();
            } else {
                h.activate();
            }
        }
    }

    /// Win+Shift+Up and Down without Explorer: the window in front as tall as the screen, or
    /// as it was.
    pub(crate) fn taller(&mut self, up: bool) {
        let Some(h) = self.dock.list.foreground else {
            return;
        };
        let listed = self.dock.list.entries.iter().any(|e| e.hwnd == h);
        let can = listed && h.can_resize();
        if !can || h.is_minimized() || h.is_maximized() || h.is_hung() {
            return;
        }
        let (Some(mon), Some(window)) = (monitor::of_window(h), h.rect()) else {
            return;
        };
        let frame = dwm::frame_bounds(h).unwrap_or(window);
        let tall = PxRect {
            top: mon.work.top,
            bottom: mon.work.bottom,
            ..frame
        };
        if up {
            self.snap_restore.entry(h).or_insert(window);
            h.move_to(snap::outer(tall, window, frame));
        } else if let Some(r) = self.snap_restore.remove(&h) {
            h.move_to(r);
        }
    }

    /// Win+W: the gadgets come to the front, as Windows 7's with Win+G.
    pub(crate) fn gadgets_to_front(&self) {
        if let Some(exe) = companion_path("crowshell-gadgets.exe")
            && let Err(e) = crow_win32::shell::run(&exe, "--front")
        {
            eprintln!("gadgets: {e}");
        }
    }

    /// Win+G: how the PC is doing.
    pub(crate) fn numbers(&mut self, win: Win) {
        if self.settings.pc_info {
            self.reveal(win, 0);
            self.toggle_monitor(win);
        } else if let Err(e) = crate::open_companion("crowshell-tasks.exe", "taskmgr.exe") {
            crate::failed("Tasks", &e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_that_is_registered_is_for_something() {
        use crow_win32::winkey::{Action, set_snap};
        set_snap(true);
        for k in KEYS {
            assert!(Action::for_shortcut((*k).into(), false).is_some(), "{k:#x}");
        }
        for k in SHIFT_KEYS {
            assert!(Action::for_shortcut((*k).into(), true).is_some(), "{k:#x}");
        }
        set_snap(false);
    }
}
