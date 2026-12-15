//! Says once a day when a drive is almost full, which Explorer does while it runs: at each
//! hour the dock's clock comes past, the drives of this PC's own are asked how much is free.

use crow_win32::Win;

use crate::App;

/// Windows needs some room to work.
const SYSTEM_LEAST: u64 = 1 << 30;
/// Smaller than this, a drive is no place for files (a recovery partition with a letter).
const SMALL: u64 = 4 << 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Full {
    /// "C:".
    pub letter: String,
    pub free: u64,
    pub total: u64,
}

/// Whether there is hardly any room left. (Pure; unit tested.)
fn low(system: bool, free: u64, total: u64) -> bool {
    total >= SMALL && (system && free < SYSTEM_LEAST || free / 3 < total / 100)
}

/// The drives that are almost full. (A thread's: a disk may have to start up for it.)
pub fn look() -> Vec<Full> {
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    ('A'..='Z')
        .filter_map(|c| {
            let root = format!("{c}:\\");
            if !crow_win32::files::is_on_fixed_drive(&root) {
                return None;
            }
            let (free, total) = crow_win32::files::free_space(&root)?;
            let letter = format!("{c}:");
            low(letter.eq_ignore_ascii_case(&system), free, total).then_some(Full {
                letter,
                free,
                total,
            })
        })
        .collect()
}

fn size(b: u64) -> String {
    let gb = b as f64 / f64::from(1 << 30);
    match gb {
        g if g < 1.0 => format!("{:.0} MB", gb * 1024.0),
        g if g < 10.0 => format!("{gb:.1} GB"),
        _ => format!("{gb:.0} GB"),
    }
}

/// Which drives were told of today: "2026-12-10 C: D:". (Pure; unit tested.)
fn told(text: &str, today: &str) -> Vec<String> {
    let mut words = text.split_whitespace();
    match words.next() {
        Some(day) if day == today => words.map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn file() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(dir.join("CrowShell").join("space-told"))
}

impl App {
    /// Once an hour: the drives are looked at.
    pub(crate) fn check_space(&mut self, win: Win) {
        let hour = crow_win32::clock::now().hour();
        let first = self.space_hour.is_none();
        if self.space_hour == Some(hour) || self.measure.is_some() {
            return;
        }
        self.space_hour = Some(hour);
        self.look_for_shortcut_keys(win);
        self.look_for_updates(win);
        // Explorer says it itself; and there is more urgent work at the start.
        if first || self.explorer || !self.settings.space_banners {
            return;
        }
        self.look_at_space(win);
    }

    pub(crate) fn space_found(&mut self, win: Win, full: Vec<Full>) {
        let minute = {
            let t = crow_win32::clock::now();
            t.hour() * 60 + t.minute()
        };
        if full.is_empty() || self.settings.quiet_at(minute) || !self.fullscreen.is_empty() {
            return; // the next hour comes
        }
        let t = crow_win32::clock::now();
        let today = format!("{}-{:02}-{:02}", t.year(), t.month(), t.day());
        let path = file();
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
        let mut said = told(&text.unwrap_or_default(), &today);
        let Some(f) = full.into_iter().find(|f| !said.contains(&f.letter)) else {
            return;
        };
        said.push(f.letter.clone());
        if let Some(p) = path {
            let _ = std::fs::write(p, format!("{today} {}", said.join(" ")));
        }
        self.device_banner(
            win,
            "Storage",
            format!("{} is almost full", f.letter),
            format!(
                "{} of {} are free. Click to make room.",
                size(f.free),
                size(f.total)
            ),
            Some("crowshell-settings.exe storage".into()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn almost_full_is_almost_full() {
        const GB: u64 = 1 << 30;
        assert!(low(true, GB / 2, 1000 * GB));
        assert!(low(false, 20 * GB, 1000 * GB));
        assert!(!low(false, 40 * GB, 1000 * GB));
        // Of a small system drive, a little is enough.
        assert!(!low(true, 2 * GB, 30 * GB));
        assert!(low(true, GB / 2, 30 * GB));
        assert!(!low(false, 0, 500 << 20));
        assert_eq!(size(700 << 20), "700 MB");
        assert_eq!(size(3 * GB / 2), "1.5 GB");
        assert_eq!(size(931 * GB), "931 GB");
    }

    #[test]
    fn once_a_day() {
        assert_eq!(told("2026-12-10 C: D:", "2026-12-10"), ["C:", "D:"]);
        assert!(told("2026-12-09 C:", "2026-12-10").is_empty());
        assert!(told("", "2026-12-10").is_empty());
        for f in look() {
            assert!(f.free < f.total);
        }
    }
}
