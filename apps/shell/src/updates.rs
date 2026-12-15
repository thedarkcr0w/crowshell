//! A newer CrowShell is out: said once in a banner, when the user turned on "Check once a day"
//! in Settings > About (off unless asked for: CrowShell never goes on the internet unasked).
//!
//! The dock itself never asks GitHub. At each hour its clock comes past (no timer of its own),
//! it looks whether the daily check is due (`crow_config::update`) and then starts Settings'
//! short-lived helper, `crowshell-settings --check-updates`, which asks, notes the time of the
//! answer and what it found, and posts [`update::FOUND_MESSAGE`] when it found a newer
//! version. A check that could not reach GitHub is not noted, and is tried again an hour later.

use std::os::windows::process::CommandExt;

use crow_config::update::{self, Version};
use crow_win32::Win;

use crate::App;

/// Settings' helper is a console program in debug builds: no window for it.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The id of [`update::FOUND_MESSAGE`].
pub(crate) fn found_message() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| crow_win32::msg::register(update::FOUND_MESSAGE))
}

impl App {
    /// At each hour the clock comes past: tells of what was found and not told yet, and starts
    /// the daily check when it is due.
    pub(crate) fn look_for_updates(&mut self, win: Win) {
        if self.measure.is_some() {
            return;
        }
        let prefs = update::Update::load();
        if !prefs.daily {
            return;
        }
        self.tell_of_update(win);
        if !prefs.due(update::now()) {
            return;
        }
        let Some(exe) = crate::companion_path("crowshell-settings.exe") else {
            return;
        };
        let started = std::process::Command::new(exe)
            .arg("--check-updates")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Err(e) = started {
            eprintln!("the check for updates did not start: {e}");
        }
    }

    /// The daily check found a newer version ([`update::FOUND_MESSAGE`]), or the hour came: a
    /// banner says so, once for each version, and not over a game or in quiet hours (then the
    /// next hour does).
    pub(crate) fn tell_of_update(&mut self, win: Win) {
        let Some(now) = Version::parse(crow_config::CROWSHELL_VERSION) else {
            return;
        };
        let found = update::found();
        if !update::to_tell(&now, found.as_ref(), update::told().as_ref()) {
            return;
        }
        let minute = {
            let t = crow_win32::clock::now();
            t.hour() * 60 + t.minute()
        };
        if self.settings.quiet_at(minute) || !self.fullscreen.is_empty() {
            return;
        }
        let Some(v) = found else {
            return;
        };
        let _ = update::set_told(&v);
        self.device_banner(
            win,
            "CrowShell",
            format!("CrowShell {v} is available"),
            "Click to see what is new and to install it.".into(),
            Some("crowshell-settings.exe about".into()),
        );
    }
}
