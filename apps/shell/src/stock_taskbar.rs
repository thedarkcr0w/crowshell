//! Runs the dock in place of the stock taskbar while Explorer runs (compatibility mode).
//!
//! While the dock runs, the taskbar is set to auto-hide (so Windows releases its screen space)
//! and its window is hidden. The original setting is saved to a file before anything changes,
//! and restored on exit, by the Ctrl+Alt+Shift+R hotkey, or, after a crash, at the next start
//! (also `crowshell --restore-taskbar`). The taskbars of other monitors are hidden too while the
//! dock has mirrors there (`set_secondaries`); otherwise they stay, auto-hiding.

use std::path::PathBuf;

use crow_win32::{Hwnd, taskbar};

fn state_file() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(base)
            .join("CrowShell")
            .join("stock-taskbar-state"),
    )
}

/// What the taskbar was like, as a run kept it that did not restore it.
fn kept() -> Option<u32> {
    let text = std::fs::read_to_string(state_file()?).ok()?;
    text.trim().parse().ok()
}

/// Restores the taskbar if a previous run hid it and did not restore it (crash, kill, or
/// Explorer was gone by then). Returns whether a repair happened.
pub fn repair() -> bool {
    let Some(path) = state_file().filter(|p| p.is_file()) else {
        return false;
    };
    // Without Explorer there is nobody to tell: it stays kept until there is.
    let Some(p) = taskbar::primary() else {
        return false;
    };
    if let Some(original) = kept() {
        taskbar::set_state(original);
    }
    taskbar::set_visible(p, true);
    for s in taskbar::secondaries() {
        taskbar::set_visible(s, true);
    }
    let _ = std::fs::remove_file(&path);
    true
}

/// Hides the stock taskbar for as long as it lives.
pub struct StockTaskbar {
    original: u32,
    /// The other monitors' taskbars are hidden too (the dock has mirrors there).
    secondaries: std::cell::Cell<bool>,
}

impl StockTaskbar {
    /// Saves the current state, then hides the taskbar. Does nothing (returns an error) when
    /// there is no taskbar or the state cannot be saved, so nothing is changed that could not
    /// be undone after a crash.
    pub fn hide() -> Result<Self, String> {
        let primary = taskbar::primary().ok_or("no stock taskbar (Explorer not running?)")?;
        // One from a run that could not restore it: it auto-hides since then.
        let original = kept().unwrap_or_else(taskbar::state);
        let path = state_file().ok_or("LOCALAPPDATA is not set")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, original.to_string())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        taskbar::set_state(taskbar::ABS_AUTOHIDE | (original & taskbar::ABS_ALWAYSONTOP));
        taskbar::set_visible(primary, false);
        taskbar::hide_thumbnails();
        Ok(Self {
            original,
            secondaries: std::cell::Cell::new(false),
        })
    }

    /// Hides (or shows again) the other monitors' taskbars.
    pub fn set_secondaries(&self, hide: bool) {
        if self.secondaries.replace(hide) != hide || hide {
            for s in taskbar::secondaries() {
                if s.is_visible() == hide {
                    taskbar::set_visible(s, !hide);
                }
            }
        }
    }

    /// Whether `h` is a taskbar window this keeps hidden.
    pub fn is_taskbar(&self, h: Hwnd) -> bool {
        taskbar::primary() == Some(h)
            || (self.secondaries.get() && taskbar::secondaries().contains(&h))
    }

    /// Whether `h` is one of the taskbar's popups that must stay hidden with it.
    pub fn is_taskbar_popup(&self, h: Hwnd) -> bool {
        h.class_name() == taskbar::THUMBNAIL_CLASS
    }

    /// Hides the taskbar (and its thumbnail popups) again after Explorer showed them.
    pub fn enforce(&self) {
        if let Some(p) = taskbar::primary()
            && p.is_visible()
        {
            taskbar::set_visible(p, false);
        }
        if self.secondaries.get() {
            for s in taskbar::secondaries() {
                if s.is_visible() {
                    taskbar::set_visible(s, false);
                }
            }
        }
        taskbar::hide_thumbnails();
    }

    /// After Explorer restarted (new taskbar window): auto-hide and hide again.
    pub fn reapply(&self) {
        taskbar::set_state(taskbar::ABS_AUTOHIDE | (self.original & taskbar::ABS_ALWAYSONTOP));
        self.enforce();
    }
}

impl Drop for StockTaskbar {
    fn drop(&mut self) {
        // Explorer remembers that its taskbar hides. Where it was closed meanwhile, it is told
        // when it is there again (`repair`).
        let Some(p) = taskbar::primary() else { return };
        taskbar::set_state(self.original);
        taskbar::set_visible(p, true);
        for s in taskbar::secondaries() {
            taskbar::set_visible(s, true);
        }
        if let Some(path) = state_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}
