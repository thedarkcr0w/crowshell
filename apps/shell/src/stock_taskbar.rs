//! Runs the dock in place of the stock taskbar while Explorer runs (compatibility mode).
//!
//! While the dock runs, the taskbar is set to auto-hide (so Windows releases its screen space)
//! and its window is hidden. The original setting is saved to a file before anything changes,
//! and restored on exit, by the Ctrl+Alt+Shift+R hotkey, or, after a crash, at the next start
//! (also `crowshell --restore-taskbar`). Only the primary taskbar is hidden: the dock is on the
//! primary monitor, and taskbars on other monitors stay (auto-hiding, like the primary one).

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

/// Restores the taskbar if a previous run hid it and did not restore it (crash, kill).
/// Returns whether a repair happened.
pub fn repair() -> bool {
    let Some(path) = state_file() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    if let Ok(original) = text.trim().parse::<u32>() {
        taskbar::set_state(original);
    }
    if let Some(p) = taskbar::primary() {
        taskbar::set_visible(p, true);
    }
    let _ = std::fs::remove_file(&path);
    true
}

/// Hides the stock taskbar for as long as it lives.
pub struct StockTaskbar {
    original: u32,
}

impl StockTaskbar {
    /// Saves the current state, then hides the taskbar. Does nothing (returns an error) when
    /// there is no taskbar or the state cannot be saved, so nothing is changed that could not
    /// be undone after a crash.
    pub fn hide() -> Result<Self, String> {
        let primary = taskbar::primary().ok_or("no stock taskbar (Explorer not running?)")?;
        let original = taskbar::state();
        let path = state_file().ok_or("LOCALAPPDATA is not set")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, original.to_string())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        taskbar::set_state(taskbar::ABS_AUTOHIDE | (original & taskbar::ABS_ALWAYSONTOP));
        taskbar::set_visible(primary, false);
        taskbar::hide_thumbnails();
        Ok(Self { original })
    }

    /// Whether `h` is the primary taskbar window.
    pub fn is_taskbar(&self, h: Hwnd) -> bool {
        taskbar::primary() == Some(h)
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
        taskbar::set_state(self.original);
        if let Some(p) = taskbar::primary() {
            taskbar::set_visible(p, true);
        }
        if let Some(path) = state_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}
