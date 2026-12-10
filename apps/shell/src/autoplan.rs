//! Power plans that are used by themselves (Settings > Power > Power plan maker, "Automatic";
//! [`crow_config::power`] has the rules): looked at when a window fills a display, the
//! windows there are change, the PC is plugged in or not, and each minute, if any rule is on.
//! The plan there was is noted in a file, so that the next dock puts it back after a crash.

use std::path::PathBuf;
use std::sync::Mutex;

use crow_config::power::{Held, Now, step};
use crow_win32::powerplan::{GUID, id_text, parse_id};
use crow_win32::{clock, power};

use crate::App;

/// What the dock switched to, and what there was.
#[derive(Default)]
pub struct AutoPlan {
    held: Held<GUID>,
}

fn file() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("power").join("switched"))
}

/// What a dock that crashed left.
fn parse(text: &str) -> Held<GUID> {
    let (ours, before) = text.trim().split_once(' ')?;
    Some((parse_id(ours)?, parse_id(before)?))
}

fn note(held: Held<GUID>) {
    let Some(f) = file() else { return };
    let done = match held {
        None => std::fs::remove_file(&f).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        }),
        Some((ours, before)) => f
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&f, format!("{} {}", id_text(&ours), id_text(&before)))),
    };
    if let Err(e) = done {
        eprintln!("power plan not noted: {e}");
    }
}

/// The plan to use; threads take it one after the other, so the last one stays.
static NEXT: Mutex<Option<GUID>> = Mutex::new(None);

/// Uses a plan, on a thread of its own: Windows tells every driver.
fn set(plan: GUID) {
    if let Ok(mut n) = NEXT.lock() {
        *n = Some(plan);
    }
    let spawned = std::thread::Builder::new()
        .name("power-plan".into())
        .spawn(|| {
            let next = NEXT.lock().ok().and_then(|mut n| n.take());
            if let Some(p) = next
                && let Err(e) = power::set_plan(&p)
            {
                eprintln!("power plan not changed: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("power plan not changed: {e}");
    }
}

impl App {
    /// Takes over from a dock that crashed.
    pub fn start_plans(&mut self) {
        let text = file().and_then(|f| std::fs::read_to_string(f).ok());
        self.auto_plan.held = text.and_then(|t| parse(&t));
        self.check_plan();
    }

    /// Uses the plan that is wanted now, or the one there was.
    pub fn check_plan(&mut self) {
        let rules = &self.settings.power;
        if self.measure.is_some() || (!rules.on && self.auto_plan.held.is_none()) {
            return;
        }
        let apps: Vec<&str> = self.dock.apps.programs().collect();
        let t = clock::now();
        let now = Now {
            full_screen: !self.fullscreen.is_empty(),
            apps: &apps,
            on_battery: power::status().on_ac == Some(false),
            minute: t.hour() * 60 + t.minute(),
        };
        let want = rules.wanted(&now).and_then(|(p, _)| parse_id(p));
        if want != self.auto_plan.held.map(|h| h.0) {
            self.use_plan(want, set);
        }
    }

    fn use_plan(&mut self, want: Option<GUID>, set: fn(GUID)) {
        // A plan that was deleted is not used.
        let plans = power::plans();
        let there = |g: &GUID| plans.iter().any(|p| p.guid == *g);
        let Some(active) = plans.iter().find(|p| p.active).map(|p| p.guid) else {
            return;
        };
        let (to, held) = step(active, self.auto_plan.held, want.filter(there));
        if held != self.auto_plan.held {
            note(held);
            self.auto_plan.held = held;
        }
        if let Some(p) = to.filter(there) {
            set(p);
        }
    }

    /// The dock ends: the plan there was is back.
    pub fn end_plans(&mut self) {
        if self.measure.is_none() && self.auto_plan.held.is_some() {
            self.use_plan(None, |p| {
                // Nothing would wait for a thread any more.
                if let Err(e) = power::set_plan(&p) {
                    eprintln!("power plan not changed: {e}");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_crashed_dock_left() {
        let (a, b) = (power::BALANCED, GUID::from_u128(7));
        let text = format!("{} {}\n", id_text(&a), id_text(&b));
        assert_eq!(parse(&text), Some((a, b)));
        assert_eq!(parse("x y"), None);
        assert_eq!(parse(""), None);
    }
}
