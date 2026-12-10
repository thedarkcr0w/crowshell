//! What rings though the window is closed: written down (`clock-next` beside the settings), for
//! the dock to start Clock again in time.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum What {
    /// Minutes after midnight, and its days.
    Alarm(u16, u8),
    /// How long it was set to.
    Timer(u32),
    Snooze,
}

/// Seconds since 1970.
pub fn unix() -> u64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH);
    t.map_or(0, |d| d.as_secs())
}

/// The dock's, which is why it starts with the second it is for.
fn to_text(all: &[(u64, What)]) -> String {
    let mut all = all.to_vec();
    all.sort_unstable();
    let line = |(at, w): &(u64, What)| match w {
        What::Alarm(m, days) => format!("{at} alarm {m} {days}\n"),
        What::Timer(set) => format!("{at} timer {set}\n"),
        What::Snooze => format!("{at} snooze\n"),
    };
    all.iter().map(line).collect()
}

fn parse(s: &str) -> Vec<(u64, What)> {
    let line = |l: &str| {
        let mut it = l.split(' ');
        let at = it.next()?.parse().ok()?;
        let what = match it.next()? {
            "alarm" => What::Alarm(it.next()?.parse().ok()?, it.next()?.parse().ok()?),
            "timer" => What::Timer(it.next()?.parse().ok()?),
            "snooze" => What::Snooze,
            _ => return None,
        };
        Some((at, what))
    };
    s.lines().filter_map(line).collect()
}

/// Writes down what is still to come, beside Clock's file.
pub fn write(file: &Path, all: &[(u64, What)]) {
    let p = file.with_file_name("clock-next");
    // What the dock took of it is here already.
    let _ = std::fs::remove_file(file.with_file_name("clock-now"));
    if all.is_empty() {
        let _ = std::fs::remove_file(p);
    } else if let Err(e) = crow_win32::saving::whole_with(&p, to_text(all).as_bytes()) {
        eprintln!("{}: {e}", p.display());
    }
}

/// What was written down and has come since; from now on it is Clock's again. The dock moves
/// what it starts Clock for to `clock-now`.
pub fn take(file: &Path) -> Vec<(u64, What)> {
    let mut all = Vec::new();
    for name in ["clock-now", "clock-next"] {
        let p = file.with_file_name(name);
        if let Ok(s) = std::fs::read_to_string(&p) {
            let _ = std::fs::remove_file(&p);
            all.extend(parse(&s));
        }
    }
    let now = unix();
    all.retain(|(at, _)| *at <= now);
    all.sort_unstable();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_down_and_read() {
        let dir = std::env::temp_dir().join(format!("crow-clock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clock");
        let now = unix();
        let all = [
            (now + 500, What::Snooze),
            (now - 5, What::Timer(300)),
            (now - 9, What::Alarm(420, 62)),
        ];
        write(&file, &all);
        let text = std::fs::read_to_string(dir.join("clock-next")).unwrap();
        assert!(text.starts_with(&format!("{} alarm 420 62\n", now - 9)));
        let due = [all[2], all[1]];
        assert_eq!(take(&file), due);
        assert_eq!(take(&file), []);
        assert_eq!(
            parse("x\n1 what\n2 timer\n3 timer 4"),
            [(3, What::Timer(4))]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
