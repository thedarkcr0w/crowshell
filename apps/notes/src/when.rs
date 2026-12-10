//! Times of day for reminders. Moments are seconds since 1970 (UTC), as the file keeps them.

use crow_win32::clock::{self, LocalTime};

use crate::store::now;

const DAY: u64 = 24 * 60 * 60;

/// A moment in local time.
pub fn local(t: u64) -> Option<LocalTime> {
    clock::from_unix(t)
}

fn text(v: Vec<u16>) -> String {
    String::from_utf16_lossy(&v)
}

/// "18:00", "Fri 18:00", or the date if it is further away.
pub fn words(t: u64) -> String {
    let Some(l) = local(t) else {
        return String::new();
    };
    let time = text(l.time_short());
    let n = clock::now();
    if (l.year(), l.month(), l.day()) == (n.year(), n.month(), n.day()) {
        return time;
    }
    if t.abs_diff(now()) < 6 * DAY && t > now() {
        return format!("{} {time}", text(l.date_picture("ddd")));
    }
    format!("{} {time}", text(l.date_short()))
}

/// When it is some time of the day, `days` from now.
pub fn at(days: u64, hour: u32, minute: u32) -> u64 {
    let n = clock::now();
    let past = u64::from(n.hour()) * 3600 + u64::from(n.minute()) * 60 + u64::from(n.second());
    let t = now() + days * DAY + u64::from(hour) * 3600 + u64::from(minute) * 60;
    clock::at_minute(t.saturating_sub(past), hour * 60 + minute)
}

/// The next time it is some time of the day.
pub fn next(hour: u32, minute: u32) -> u64 {
    let today = at(0, hour, minute);
    if today > now() {
        today
    } else {
        at(1, hour, minute)
    }
}

/// The hour and minute of a time typed: "18:00", "1830", "7", "6:30 pm".
pub fn read(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().to_lowercase();
    let (s, half) = match s.trim_end_matches(['m', '.']).chars().next_back() {
        Some('p') => (s, Some(12)),
        Some('a') => (s, Some(0)),
        _ => (s, None),
    };
    let s = s.trim_end_matches(['m', '.', 'a', 'p', ' ']);
    let (h, m) = match s.split_once([':', '.']) {
        Some((h, m)) => (h.parse().ok()?, m.parse().ok()?),
        None if !s.bytes().all(|b| b.is_ascii_digit()) => return None,
        None if s.len() >= 3 => {
            let (h, m) = s.split_at(s.len() - 2);
            (h.parse().ok()?, m.parse().ok()?)
        }
        None => (s.parse().ok()?, 0),
    };
    let h: u32 = match half {
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(add) => h % 12 + add,
        None => h,
    };
    (h < 24 && m < 60).then_some((h, m))
}

/// What a field for a time starts with: the next half hour.
pub fn suggestion() -> String {
    let n = clock::now();
    let m = (u32::from(n.hour()) * 60 + u32::from(n.minute())) / 30 * 30 + 30;
    format!("{}:{:02}", m / 60 % 24, m % 60)
}

/// A typed time some minutes later or earlier.
pub fn moved(s: &str, by: i32) -> Option<String> {
    let (h, m) = read(s)?;
    let all = (h * 60 + m) as i32;
    let step = by.abs();
    // To the next round one first.
    let to = if by > 0 {
        (all / step + 1) * step
    } else {
        (all - 1).div_euclid(step) * step
    };
    let to = to.rem_euclid(24 * 60);
    Some(format!("{}:{:02}", to / 60, to % 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times() {
        for (s, wants) in [
            ("18:00", Some((18, 0))),
            ("1830", Some((18, 30))),
            ("730", Some((7, 30))),
            (" 7 ", Some((7, 0))),
            ("6:30 pm", Some((18, 30))),
            ("12 am", Some((0, 0))),
            ("12pm", Some((12, 0))),
            ("8.15 a.m.", Some((8, 15))),
            ("24:00", None),
            ("13 pm", None),
            ("9:75", None),
            ("", None),
            ("soon", None),
            ("pm", None),
        ] {
            assert_eq!(read(s), wants, "{s}");
        }
    }

    #[test]
    fn moves_to_round_times() {
        assert_eq!(moved("18:03", 5).as_deref(), Some("18:05"));
        assert_eq!(moved("18:05", -5).as_deref(), Some("18:00"));
        assert_eq!(moved("23:58", 5).as_deref(), Some("0:00"));
        assert_eq!(moved("0:00", -5).as_deref(), Some("23:55"));
        assert_eq!(moved("x", 5), None);
        assert!(read(&suggestion()).is_some());
    }

    #[test]
    fn the_next_time_is_ahead() {
        for h in 0..24 {
            let t = next(h, 30);
            assert!(t > now() && t <= now() + DAY + 1);
            let l = local(t).unwrap();
            // But for the hour that is not there in spring.
            assert!(u32::from(l.hour()).abs_diff(h) % 22 <= 1 && l.minute() == 30);
        }
        // Also when the clocks were changed until then.
        for days in 0..400 {
            let l = local(at(days, 9, 5)).unwrap();
            assert_eq!((l.hour(), l.minute(), l.second()), (9, 5, 0));
        }
        assert!(!words(now() + 60).is_empty());
    }
}
