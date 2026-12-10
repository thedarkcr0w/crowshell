//! Folders that other programs show in Explorer's own windows ("Show in folder" in a browser,
//! `explorer.exe /select,...`), where Explorer is not the shell: Files opens on the same
//! folder, Explorer's window is closed, and the Explorer that was started for it is ended when
//! it has nothing left to show. `dock.folder_windows = false` leaves them alone.
//!
//! An Explorer that is started while CrowShell's desktop is there does not become the shell.
//! Where it does all the same, though nobody asked for it, it is closed again, a few times.

use std::time::Duration;

use crow_win32::winevent::{EVENT_OBJECT_SHOW, WinEvent};
use crow_win32::{Hwnd, Win, folderwin};

use crate::{App, TIMER_CLOSE, companion_path, debug};

const FILES: &str = "CrowShell.Files";
/// How often Explorer is closed again that nobody asked for.
const CLOSES: u32 = 3;

/// What to open in Files. (Pure but for `is_there`; unit tested.)
#[derive(Debug, PartialEq, Eq)]
enum Open {
    /// Files with these arguments.
    Files(Vec<String>),
    /// Something that is no folder on a disk (the Recycle Bin, the Control Panel).
    Other(String),
}

fn what(s: &folderwin::Shown, is_there: &dyn Fn(&str) -> bool) -> Open {
    if s.folder.starts_with("::") || s.folder.is_empty() {
        return Open::Other(s.folder.clone());
    }
    match &s.selected {
        Some(p) if is_there(p) => Open::Files(vec!["--select".into(), p.clone()]),
        _ => Open::Files(vec![s.folder.clone()]),
    }
}

impl App {
    /// Whether Explorer's folder windows are CrowShell's to take over: Explorer is off, by
    /// the setting, or because it is not the shell now.
    fn takes_folders(&self) -> bool {
        (self.settings.without_explorer || !self.explorer)
            && self.settings.folder_windows
            && !(self.explorer_wanted && self.explorer)
            && !self.calling_explorer
            && self.measure.is_none()
    }

    /// Windows came: are any of them Explorer's folders?
    pub(crate) fn look_for_folders(&mut self, events: &[WinEvent]) {
        if !self.takes_folders() {
            return;
        }
        for e in events {
            let shown = e.event == EVENT_OBJECT_SHOW && e.is_window_itself();
            if !shown || self.taken.contains(&e.hwnd) || !folderwin::is_one(e.hwnd) {
                continue;
            }
            self.taken.retain(|h| h.is_window());
            self.taken.push(e.hwnd);
            let h = e.hwnd;
            let spawned = std::thread::Builder::new()
                .name("folder-window".into())
                .spawn(move || take_over(h));
            if let Err(e) = spawned {
                eprintln!("folder window: {e}");
            }
        }
    }

    /// Explorer became the shell. Unless the user asked for it, it goes again.
    pub(crate) fn explorer_came(&mut self, win: Win) {
        if self.calling_explorer {
            self.explorer_wanted = true; // and stays, also when it crashes
        } else if self.settings.without_explorer
            && self.takes_folders()
            && self.closed_again < CLOSES
        {
            self.closed_again += 1;
            if debug() {
                eprintln!("folder window: Explorer became the shell; it is closed again");
            }
            // At sign-in, not before it had time to start what it starts then.
            win.set_timer(TIMER_CLOSE, crate::close_wait());
        }
    }
}

/// Opens in Files what a window of Explorer's shows, and closes that.
fn take_over(h: Hwnd) {
    let _com = match crow_win32::com::init_sta() {
        Ok(c) => c,
        Err(e) => return eprintln!("folder window: {e}"),
    };
    let pid = h.process_id();
    let Some(s) = read(h) else {
        return eprintln!("folder window: what it shows isn't known; it stays");
    };
    if debug() {
        eprintln!("folder window: {s:?}");
    }
    let is_there = |p: &str| std::path::Path::new(p).exists();
    let files = match what(&s, &is_there) {
        Open::Files(args) => companion_path("crowshell-files.exe")
            .and_then(|exe| std::process::Command::new(exe).args(args).spawn().ok())
            .map(|c| c.id()),
        // What only Explorer can show stays there: opened again, it would be taken over again,
        // and so on.
        Open::Other(p) if p.is_empty() || !crow_win32::shell::opens_in_ours(&p) => None,
        Open::Other(p) => {
            if let Err(e) = crow_win32::shell::open(&p) {
                return eprintln!("folder window: {p}: {e}");
            }
            Some(0)
        }
    };
    let Some(files) = files else {
        return eprintln!("folder window: Files didn't open; it stays");
    };
    // Explorer's goes when Files is there: the next window is in front then.
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        let ours = folderwin::visible_of(files);
        if let Some(w) = ours.iter().find(|w| w.class_name() == FILES) {
            w.activate();
            break;
        }
    }
    h.post(crow_win32::msg::WM_CLOSE, 0, 0);
    // The Explorer that was started for it usually ends by itself.
    std::thread::sleep(Duration::from_secs(15));
    if let Some(pid) = pid
        && folderwin::end_idle(pid)
        && debug()
    {
        eprintln!("folder window: ended Explorer ({pid})");
    }
}

/// What the window shows, as soon as it is known; what is selected comes a little later.
fn read(h: Hwnd) -> Option<folderwin::Shown> {
    let mut last = None;
    let mut known = 0;
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(120));
        if !h.is_window() {
            return None;
        }
        match folderwin::read(h) {
            Ok(Some(s)) if s.selected.is_some() => return Some(s),
            Ok(Some(s)) => {
                last = Some(s);
                known += 1;
                if known > 5 {
                    break;
                }
            }
            Ok(None) => {}
            Err(e) if debug() => eprintln!("folder window: {e}"),
            Err(_) => {}
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_opens_on_the_same() {
        let shown = |folder: &str, selected: Option<&str>| folderwin::Shown {
            folder: folder.into(),
            selected: selected.map(Into::into),
        };
        let there = |p: &str| p == r"C:\a\x.txt";
        let s = shown(r"C:\a", Some(r"C:\a\x.txt"));
        let want = vec!["--select".to_string(), r"C:\a\x.txt".into()];
        assert_eq!(what(&s, &there), Open::Files(want));
        // What is selected isn't a file.
        let s = shown(r"C:\a", Some("::{x}"));
        assert_eq!(what(&s, &there), Open::Files(vec![r"C:\a".into()]));
        let s = shown(r"\\pc\a", None);
        assert_eq!(what(&s, &there), Open::Files(vec![r"\\pc\a".into()]));
        let s = shown("::{645FF040-5081-101B-9F08-00AA002F954E}", None);
        assert!(matches!(what(&s, &there), Open::Other(_)));
    }
}
