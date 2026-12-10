//! Times as people say them.

use crow_win32::clock::{self, LocalTime};

/// Seconds from 1601, where Windows' file times begin, to 1970.
const TO_1970: u64 = 11_644_473_600;

fn now() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0, |t| (t.as_secs() + TO_1970) * 10_000_000)
}

/// A time counted from 1970 as a file time.
pub fn from_1970(seconds: u64) -> u64 {
    (seconds + TO_1970) * 10_000_000
}

fn day(t: &LocalTime) -> i64 {
    clock::day_number(t.year(), t.month(), t.day())
}

/// A file time (UTC): "today at 14:05", "yesterday at 9:12", "7 December 2026".
pub fn when(t: u64) -> String {
    let Some(at) = clock::from_file_time(t) else {
        return "at some time".into();
    };
    let time = String::from_utf16_lossy(&at.time_short());
    match day(&clock::now()) - day(&at) {
        0 => format!("today at {time}"),
        1 => format!("yesterday at {time}"),
        _ => date(t),
    }
}

/// The day of a file time.
pub fn date(t: u64) -> String {
    clock::from_file_time(t)
        .map(|t| String::from_utf16_lossy(&t.date_short()))
        .unwrap_or_default()
}

/// Days since a file time.
pub fn days_since(t: u64) -> u64 {
    now().saturating_sub(t) / (10_000_000 * 86_400)
}

/// Days until a file time; `None` when it is past.
pub fn days_until(t: u64) -> Option<u64> {
    Some(t.checked_sub(now())? / (10_000_000 * 86_400))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days() {
        const DAY: u64 = 10_000_000 * 86_400;
        let t = now();
        assert!(when(t).starts_with("today"));
        assert_eq!(days_since(t - 3 * DAY), 3);
        assert_eq!(days_since(t + DAY), 0);
        assert_eq!(days_until(t - 1), None);
        assert_eq!(days_until(t + 5 * DAY + DAY / 2), Some(5));
        assert!(!date(from_1970(1_700_000_000)).is_empty());
    }
}
