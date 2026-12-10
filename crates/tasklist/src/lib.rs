//! The set of taskbar-eligible top-level windows, kept current from WinEvents.
//!
//! The list is built once by enumeration, then updated per event. Within one batch every
//! affected window is re-evaluated once, however many events it produced. Shared by the
//! spike and the shell's dock.

#![forbid(unsafe_code)]

use std::collections::HashSet;

use crow_win32::Hwnd;
use crow_win32::process;
use crow_win32::toplevel::{self, Eligibility};
use crow_win32::winevent::{self, WinEvent};

pub struct Entry {
    pub hwnd: Hwnd,
    /// UTF-16 without terminator, ready for DirectWrite.
    pub title: Vec<u16>,
    /// Executable file name, or why it is unknown.
    pub process: Vec<u16>,
    pub minimized: bool,
}

#[derive(Default)]
pub struct WindowList {
    pub entries: Vec<Entry>,
    pub foreground: Option<Hwnd>,
    /// Windows on another desktop, which are not among the `entries`.
    pub elsewhere: Vec<Entry>,
    away: HashSet<Hwnd>,
    /// Number of full rebuilds (initial one, plus one per event-queue overflow).
    pub resyncs: u64,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Executable file name, or a reason it is unknown. "Unavailable" is not the same as
/// "no process": protected processes refuse even limited queries (spec §7).
fn process_label(h: Hwnd) -> Vec<u16> {
    let Some(pid) = h.process_id() else {
        return utf16("(gone)");
    };
    match process::image_path(pid) {
        Ok(path) => utf16(path.rsplit('\\').next().unwrap_or(&path)),
        Err(_) => utf16(&format!("pid {pid} (unavailable)")),
    }
}

impl WindowList {
    /// Rebuilds from scratch by enumerating all top-level windows.
    pub fn resync(&mut self) {
        self.resyncs += 1;
        let previous: Vec<Entry> = core::mem::take(&mut self.entries);
        // EnumWindows returns z-order; list bottom-most first so that new windows, which
        // are appended, end up after older ones, approximating taskbar order.
        for h in toplevel::enumerate().into_iter().rev() {
            if !self.away.contains(&h) && toplevel::eligibility(h) == Eligibility::Listed {
                // Keep the process label if we had it; it cannot change for a live HWND.
                let process = previous
                    .iter()
                    .find(|e| e.hwnd == h)
                    .map(|e| e.process.clone())
                    .unwrap_or_else(|| process_label(h));
                self.entries.push(Entry {
                    hwnd: h,
                    title: utf16(&h.title()),
                    process,
                    minimized: h.is_minimized(),
                });
            }
        }
    }

    /// Says which windows are on other desktops; the others are here, where they are listed at
    /// all. Returns whether the list changed.
    pub fn set_elsewhere(&mut self, away: HashSet<Hwnd>) -> bool {
        if away == self.away {
            return false;
        }
        self.away = away;
        let (gone, here) = core::mem::take(&mut self.entries)
            .into_iter()
            .partition(|e| self.away.contains(&e.hwnd));
        self.entries = here;
        let (stay, back): (Vec<Entry>, Vec<Entry>) = core::mem::take(&mut self.elsewhere)
            .into_iter()
            .chain::<Vec<Entry>>(gone)
            .partition(|e| self.away.contains(&e.hwnd));
        self.elsewhere = stay;
        // Not asked whether they are visible: they are being shown just now.
        self.entries
            .extend(back.into_iter().filter(|e| e.hwnd.is_window()));
        true
    }

    pub fn position(&self, h: Hwnd) -> Option<usize> {
        self.entries.iter().position(|e| e.hwnd == h)
    }

    /// Re-evaluates one window. Returns whether the list changed.
    fn refresh(&mut self, h: Hwnd) -> bool {
        let listed = !self.away.contains(&h) && toplevel::eligibility(h) == Eligibility::Listed;
        match (self.position(h), listed) {
            (Some(i), true) => {
                let e = &mut self.entries[i];
                let title = utf16(&h.title());
                let minimized = h.is_minimized();
                let changed = e.title != title || e.minimized != minimized;
                e.title = title;
                e.minimized = minimized;
                changed
            }
            (Some(i), false) => {
                self.entries.remove(i);
                true
            }
            (None, true) => {
                self.entries.push(Entry {
                    hwnd: h,
                    title: utf16(&h.title()),
                    process: process_label(h),
                    minimized: h.is_minimized(),
                });
                true
            }
            (None, false) => false,
        }
    }

    /// Applies one batch of events. Returns whether anything visible changed.
    pub fn apply(&mut self, events: &[WinEvent], overflowed: bool) -> bool {
        if overflowed {
            self.resync();
            return true;
        }
        let mut changed = false;
        let mut dirty: Vec<Hwnd> = Vec::new();
        let mut seen: HashSet<Hwnd> = HashSet::new();
        for ev in events.iter().filter(|e| e.is_window_itself()) {
            match ev.event {
                winevent::EVENT_OBJECT_DESTROY => {
                    // The handle is already invalid and may be recycled; drop it now.
                    if let Some(i) = self.position(ev.hwnd) {
                        self.entries.remove(i);
                        changed = true;
                    }
                    if self.foreground == Some(ev.hwnd) {
                        self.foreground = None;
                    }
                    if self.away.remove(&ev.hwnd) {
                        self.elsewhere.retain(|e| e.hwnd != ev.hwnd);
                        changed = true;
                    }
                    seen.remove(&ev.hwnd);
                    dirty.retain(|h| *h != ev.hwnd);
                }
                winevent::EVENT_SYSTEM_FOREGROUND => {
                    if self.foreground != Some(ev.hwnd) {
                        self.foreground = Some(ev.hwnd);
                        changed = true;
                    }
                    if seen.insert(ev.hwnd) {
                        dirty.push(ev.hwnd);
                    }
                }
                _ => {
                    if seen.insert(ev.hwnd) {
                        dirty.push(ev.hwnd);
                    }
                }
            }
        }
        for h in dirty {
            changed |= self.refresh(h);
        }
        changed
    }
}
