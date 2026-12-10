//! Cleaning up by itself: what the user chose on the Storage page, the scheduled task that
//! does it (`crowshell-settings --clean-up`, made when it is turned on, gone when it is
//! turned off), and doing it: old temporary files, and what has been in the Recycle Bin for
//! long. Off unless the user turns it on.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crow_win32::tasksched::{self, Often};
use crow_win32::{files, recycle};

pub const FLAG: &str = "--clean-up";
const TASK: &str = r"\CrowShell clean up";
/// Temporary files younger than this stay: nobody looks while it happens.
const TEMP_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum When {
    #[default]
    Never,
    Weekly,
    /// Every day that less than a tenth of Windows' drive is free.
    Low,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Plan {
    pub when: When,
    /// Files that long in the Recycle Bin go; 0: none.
    pub days: u32,
    /// When it last did something (seconds since 1970), and how much that freed.
    pub last: Option<(u64, u64)>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            when: When::Never,
            days: 30,
            last: None,
        }
    }
}

fn file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("clean-up"))
}

impl Plan {
    fn parse(text: &str) -> Self {
        let mut p = Self::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            match (k.trim(), v.trim()) {
                ("when", "weekly") => p.when = When::Weekly,
                ("when", "low") => p.when = When::Low,
                ("days", v) => p.days = v.parse().unwrap_or(p.days),
                ("last", v) => {
                    p.last = v
                        .split_once(' ')
                        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
                }
                _ => {}
            }
        }
        p
    }

    fn text(&self) -> String {
        let when = match self.when {
            When::Never => "never",
            When::Weekly => "weekly",
            When::Low => "low",
        };
        let mut t = format!("when={when}\ndays={}\n", self.days);
        if let Some((a, b)) = self.last {
            t.push_str(&format!("last={a} {b}\n"));
        }
        t
    }

    pub fn load() -> Self {
        file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    fn save(&self) -> std::io::Result<()> {
        let f = file().ok_or_else(|| std::io::Error::other("no folder for it"))?;
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(f, self.text())
    }

    /// Keeps the plan, and makes or removes the task. Talks to a service: from a worker.
    pub fn choose(&self) -> Result<(), String> {
        match self.when {
            When::Never => {
                if tasksched::look(TASK).is_some() {
                    tasksched::delete(TASK).map_err(|e| e.message())?;
                }
            }
            when => {
                let me = std::env::current_exe().map_err(|e| e.to_string())?;
                let often = match when {
                    When::Low => Often::Daily,
                    _ => Often::Weekly,
                };
                tasksched::register(
                    TASK,
                    "Cleans up temporary files and the Recycle Bin, as chosen in CrowShell's \
                     Settings > Storage.",
                    &me.to_string_lossy(),
                    FLAG,
                    often,
                )
                .map_err(|e| e.message())?;
            }
        }
        self.save().map_err(|e| e.to_string())
    }
}

/// Seconds since 1970 of a `FILETIME`.
fn unix(t: i64) -> u64 {
    (t / 10_000_000 - 11_644_473_600).max(0) as u64
}

/// The PC is nearly full.
fn low(free: u64, total: u64) -> bool {
    total > 0 && free < total / 10
}

/// Does what is planned, without a word (what the task runs).
pub fn run() {
    let mut plan = Plan::load();
    let root = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\";
    let go = match plan.when {
        When::Never => false,
        When::Weekly => true,
        When::Low => files::free_space(&root).is_some_and(|(f, t)| low(f, t)),
    };
    if !go {
        return;
    }
    let cutoff = SystemTime::now() - TEMP_AGE;
    let mut freed = crate::storage_page::temp_folder()
        .map_or(0, |t| crate::storage_page::clean(&t, Some(cutoff)).bytes);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if plan.days > 0 {
        let before = now.saturating_sub(plan.days as u64 * 24 * 3600);
        let old: Vec<recycle::Recycled> = recycle::list()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.deleted.is_some_and(|d| unix(d) < before))
            .collect();
        let names: Vec<String> = old.iter().map(|r| r.parsing.clone()).collect();
        if !names.is_empty() && recycle::delete_quietly(&names).is_ok() {
            freed += old.iter().filter_map(|r| r.size).sum::<u64>();
        }
    }
    plan.last = Some((now, freed));
    let _ = plan.save();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_are_kept() {
        let p = Plan {
            when: When::Low,
            days: 14,
            last: Some((5, 6)),
        };
        assert_eq!(Plan::parse(&p.text()), p);
        // Off as it comes.
        assert_eq!(Plan::parse("").when, When::Never);
        assert_eq!(Plan::parse("days=x\nwhen=often"), Plan::default());
    }

    #[test]
    fn times_and_space() {
        assert_eq!(unix(116_444_736_000_000_000), 0);
        assert_eq!(unix(0), 0);
        assert!(low(9, 100) && !low(10, 100) && !low(0, 0));
    }
}
