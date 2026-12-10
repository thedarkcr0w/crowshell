//! Alarms and timers of Clock's ring though its window is closed. When it closes it writes
//! down what is to come (`clock-next`, the next first); the dock looks at it each minute,
//! when it looks at the time anyway, and starts Clock again when something is due.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crow_win32::Win;

use crate::{App, companion_path};

/// One-shot: the moment, when it is less than about a minute away.
pub const TIMER: usize = 26;

#[derive(Debug, PartialEq, Eq)]
enum Due {
    Now,
    /// In so many milliseconds.
    Soon(u32),
    /// The next minute is early enough.
    Later,
}

/// The first line begins with the second it is for.
fn due(text: &str, now: u64) -> Option<Due> {
    let at: u64 = text.split_whitespace().next()?.parse().ok()?;
    Some(match at.saturating_sub(now) {
        0 => Due::Now,
        s @ 1..=75 => Due::Soon(s as u32 * 1000),
        _ => Due::Later,
    })
}

impl App {
    pub(crate) fn look_at_alarms(&self, win: Win) {
        win.kill_timer(TIMER);
        if self.measure.is_some() {
            return;
        }
        let Some(dir) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let next = PathBuf::from(dir).join("CrowShell").join("clock-next");
        let Ok(text) = std::fs::read_to_string(&next) else {
            return; // nothing is to come
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        match due(&text, now.map_or(0, |d| d.as_secs())) {
            Some(Due::Soon(ms)) => win.set_timer(TIMER, ms),
            Some(Due::Now) => {
                // Away first: Clock is started once for it, whatever becomes of that.
                let moved = std::fs::rename(&next, next.with_file_name("clock-now"));
                if moved.is_ok()
                    && let Some(exe) = companion_path("crowshell-clock.exe")
                    && let Err(e) = crow_win32::shell::run(&exe, "--ring")
                {
                    eprintln!("clock not started: {e}");
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when() {
        let s = "1000 alarm 420 0\n2000 snooze\n";
        assert_eq!(due(s, 1000), Some(Due::Now));
        assert_eq!(due(s, 5000), Some(Due::Now));
        assert_eq!(due(s, 990), Some(Due::Soon(10_000)));
        assert_eq!(due(s, 900), Some(Due::Later));
        assert_eq!(due("what", 1), None);
        assert_eq!(due("", 1), None);
    }
}
