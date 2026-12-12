//! Local time, formatted with the user's locale settings (`GetTimeFormatEx`,
//! `GetDateFormatEx` with `LOCALE_NAME_USER_DEFAULT`).

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx,
    LOCALE_SMONTHDAY, TIME_NOSECONDS,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, SetLocalTime};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug)]
pub struct LocalTime(SYSTEMTIME);

/// A file time (100 ns units since 1601, UTC) in local time, or `None` if it cannot be
/// converted.
pub fn from_file_time(t: u64) -> Option<LocalTime> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: in and out structs outlive the calls; null time zone = the current one.
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(LocalTime(local))
}

/// The time now in a time zone of Windows' (one of [`crate::timezone::zones`]).
/// <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-systemtimetotzspecificlocaltimeex>
pub(crate) fn now_in(
    zone: &windows::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION,
) -> Option<LocalTime> {
    use windows::Win32::System::SystemInformation::GetSystemTime;
    use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTimeEx;
    let mut local = SYSTEMTIME::default();
    // SAFETY: all structures outlive the calls.
    unsafe {
        let utc = GetSystemTime();
        SystemTimeToTzSpecificLocalTimeEx(Some(zone), &utc, &mut local).ok()?;
    }
    Some(LocalTime(local))
}

/// A moment (seconds since 1970, UTC) in a time zone of Windows', its daylight saving time
/// of then included.
/// <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-filetimetosystemtime>
/// <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-systemtimetotzspecificlocaltimeex>
pub(crate) fn unix_in(
    zone: &windows::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION,
    t: u64,
) -> Option<LocalTime> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx};
    let ft = t
        .checked_mul(10_000_000)?
        .checked_add(116_444_736_000_000_000)?;
    let ft = FILETIME {
        dwLowDateTime: ft as u32,
        dwHighDateTime: (ft >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: in and out structures outlive the calls.
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTimeEx(Some(zone), &utc, &mut local).ok()?;
    }
    Some(LocalTime(local))
}

pub fn now() -> LocalTime {
    // SAFETY: no arguments; returns the structure by value.
    LocalTime(unsafe { GetLocalTime() })
}

/// A date (no time), for formatting month and day names.
pub fn date(year: u16, month: u16, day: u16) -> LocalTime {
    LocalTime(SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        wDayOfWeek: weekday(year, month, day) as u16,
        ..Default::default()
    })
}

/// Sets this PC's clock to a local date and time; needs an administrator.
/// <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-setlocaltime>
pub fn set(date: (u16, u16, u16), time: (u16, u16)) -> crate::Result<()> {
    let st = SYSTEMTIME {
        wYear: date.0,
        wMonth: date.1,
        wDay: date.2,
        wHour: time.0,
        wMinute: time.1,
        ..Default::default()
    };
    // Twice, as documented: the first call may still go by the old date's daylight saving.
    // SAFETY: the structure outlives the calls.
    unsafe {
        SetLocalTime(&st)?;
        SetLocalTime(&st)
    }
}

/// A time of a day (local), for formatting.
pub fn at(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> LocalTime {
    let mut t = date(year, month, day);
    (t.0.wHour, t.0.wMinute) = (hour, minute);
    t
}

/// A local time as a `FILETIME` (UTC), or `None` when there was no such time.
pub(crate) fn to_file_time(local: &SYSTEMTIME) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
    let mut utc = SYSTEMTIME::default();
    let mut ft = FILETIME::default();
    // SAFETY: in and out structs outlive the calls; null time zone = the current one.
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    Some(((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64)
}

/// A file time that some part of Windows counts in local time (as the network list does) as
/// one in UTC; `None` when there was no such time.
/// <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-tzspecificlocaltimetosystemtime>
pub fn local_file_time_to_utc(local: u64) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Time::FileTimeToSystemTime;
    let ft = FILETIME {
        dwLowDateTime: local as u32,
        dwHighDateTime: (local >> 32) as u32,
    };
    let mut fields = SYSTEMTIME::default();
    // SAFETY: in and out structs outlive the call.
    unsafe { FileTimeToSystemTime(&ft, &mut fields).ok()? };
    to_file_time(&fields)
}

/// A local date and time (hour, minute, second) as a file time.
pub fn file_time_at(date: (u16, u16, u16), time: (u16, u16, u16)) -> Option<u64> {
    to_file_time(&SYSTEMTIME {
        wYear: date.0,
        wMonth: date.1,
        wDay: date.2,
        wHour: time.0,
        wMinute: time.1,
        wSecond: time.2,
        ..Default::default()
    })
}

/// A moment (seconds since 1970, UTC) in local time.
pub fn from_unix(t: u64) -> Option<LocalTime> {
    // Windows counts tenths of microseconds from the year 1601.
    from_file_time(
        t.checked_mul(10_000_000)?
            .checked_add(116_444_736_000_000_000)?,
    )
}

/// The moment near `t` at which clocks here show `minute` of the day: counted from now, a time
/// of another day is off by what the clocks are put forward or back until then.
pub fn at_minute(t: u64, minute: u32) -> u64 {
    at_minute_in(t, minute, shown_minute)
}

/// The minute of the day clocks here show at a moment.
pub fn shown_minute(t: u64) -> Option<u32> {
    let l = from_unix(t)?;
    Some(u32::from(l.hour()) * 60 + u32::from(l.minute()))
}

/// [`at_minute`] where clocks show `shown`. A minute the clocks skip when they are put forward
/// is the moment as far after the jump (2:30 is 3:30 then), as Windows has it.
pub fn at_minute_in(t: u64, minute: u32, shown: impl Fn(u64) -> Option<u32>) -> u64 {
    let whole = t.saturating_add(30) / 60 * 60;
    let Some(now) = shown(whole) else { return t };
    let t = whole;
    let by = (i64::from(minute) - i64::from(now) + 720).rem_euclid(1440) - 720;
    // Not more than clocks are ever changed by.
    if by.abs() > 180 {
        return t;
    }
    let near = t.saturating_add_signed(by * 60);
    if shown(near) == Some(minute) {
        near
    } else {
        t.max(near)
    }
}

/// Day of the week, 0 = Sunday (Sakamoto's method).
pub fn weekday(year: u16, month: u16, day: u16) -> u32 {
    const T: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = year as u32 - u32::from(month < 3);
    (y + y / 4 - y / 100 + y / 400 + T[(month as usize - 1).min(11)] + day as u32) % 7
}

pub fn days_in_month(year: u16, month: u16) -> u16 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a date of the Gregorian calendar (Hinnant's method).
pub fn day_number(year: u16, month: u16, day: u16) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The year, month and day of a day number.
pub fn date_of(day: i64) -> (u16, u16, u16) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as u16, m as u16, d as u16)
}

/// Which week is a year's first, as the user's language has it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FirstWeek {
    /// The one January 1 is in.
    NewYear,
    /// The first that is all in the year.
    Whole,
    /// The first with at least four days in the year (ISO 8601).
    Most,
}

/// `LOCALE_IFIRSTWEEKOFYEAR`.
pub fn first_week() -> FirstWeek {
    use windows::Win32::Globalization::LOCALE_IFIRSTWEEKOFYEAR;
    let mut buf = [0u16; 4];
    // SAFETY: null locale = user default; `buf` holds the answer.
    unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTWEEKOFYEAR, Some(&mut buf)) };
    match buf[0] {
        0x31 => FirstWeek::Whole,
        0x32 => FirstWeek::Most,
        _ => FirstWeek::NewYear,
    }
}

/// The number of the week a date is in, where weeks begin on `first_day` (0 = Sunday).
pub fn week_number(date: (u16, u16, u16), first_day: u32, rule: FirstWeek) -> u32 {
    let into_week = |n: i64| (n + 4 - i64::from(first_day)).rem_euclid(7); // 1970-01-01: Thursday
    let begins = |year: u16| {
        let jan1 = day_number(year, 1, 1);
        let start = jan1 - into_week(jan1);
        let of_year = 7 - into_week(jan1); // days of that week in the year
        match rule {
            FirstWeek::NewYear => start,
            FirstWeek::Whole if of_year == 7 => start,
            FirstWeek::Most if of_year >= 4 => start,
            _ => start + 7,
        }
    };
    let n = day_number(date.0, date.1, date.2);
    let year = if n >= begins(date.0 + 1) {
        date.0 + 1
    } else if n >= begins(date.0) {
        date.0
    } else {
        date.0 - 1
    };
    ((n - begins(year)) / 7 + 1) as u32
}

/// The user's first day of the week, 0 = Sunday ... 6 = Saturday (`LOCALE_IFIRSTDAYOFWEEK`,
/// which counts from Monday).
pub fn first_day_of_week() -> u32 {
    use windows::Win32::Globalization::LOCALE_IFIRSTDAYOFWEEK;
    let mut buf = [0u16; 4];
    // SAFETY: null locale = user default; `buf` holds the answer.
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(&mut buf)) };
    let monday_based = String::from_utf16_lossy(&buf[..(n.max(1) as usize - 1).min(4)])
        .parse::<u32>()
        .unwrap_or(0);
    (monday_based + 1) % 7
}

impl LocalTime {
    pub fn year(&self) -> u16 {
        self.0.wYear
    }

    pub fn month(&self) -> u16 {
        self.0.wMonth
    }

    pub fn day(&self) -> u16 {
        self.0.wDay
    }

    pub fn hour(&self) -> u16 {
        self.0.wHour
    }

    pub fn minute(&self) -> u16 {
        self.0.wMinute
    }

    pub fn second(&self) -> u16 {
        self.0.wSecond
    }

    pub fn millisecond(&self) -> u16 {
        self.0.wMilliseconds
    }

    /// Milliseconds until the next minute boundary, for a one-shot clock timer.
    pub fn ms_until_next_minute(&self) -> u32 {
        let into = self.0.wSecond as u32 * 1000 + self.0.wMilliseconds as u32;
        60_000u32.saturating_sub(into).max(1)
    }

    /// Milliseconds until the next second.
    pub fn ms_until_next_second(&self) -> u32 {
        (1000 - u32::from(self.0.wMilliseconds).min(999)).max(1)
    }

    /// Time with seconds, for example "14:05:09". UTF-16, no terminator.
    pub fn time_long(&self) -> Vec<u16> {
        format(|buf| {
            // SAFETY: as in `time_short`.
            unsafe {
                GetTimeFormatEx(
                    PCWSTR::null(),
                    Default::default(),
                    Some(&self.0),
                    PCWSTR::null(),
                    buf,
                )
            }
        })
    }

    /// Short time without seconds, for example "14:05" or "2:05 PM". UTF-16, no terminator.
    pub fn time_short(&self) -> Vec<u16> {
        format(|buf| {
            // SAFETY: null locale = user default; null format = locale format; `self.0`
            // and `buf` outlive the call (the binding passes the buffer length).
            unsafe {
                GetTimeFormatEx(
                    PCWSTR::null(),
                    TIME_NOSECONDS,
                    Some(&self.0),
                    PCWSTR::null(),
                    buf,
                )
            }
        })
    }

    /// A custom time picture: "HH:mm", "h:mm tt" (Microsoft Learn: "Hour, Minute, and Second
    /// Format Pictures").
    pub fn time_picture(&self, picture: &str) -> Vec<u16> {
        let picture = crate::wide(picture);
        format(|buf| {
            // SAFETY: as in `time_short`; the picture is NUL-terminated.
            unsafe {
                GetTimeFormatEx(
                    PCWSTR::null(),
                    Default::default(),
                    Some(&self.0),
                    PCWSTR(picture.as_ptr()),
                    buf,
                )
            }
        })
    }

    /// Short date, for example "07/12/2026". UTF-16, no terminator.
    pub fn date_short(&self) -> Vec<u16> {
        self.date_flags(DATE_SHORTDATE)
    }

    /// Month and day in the user's locale order, for example "December 7" or "7 December",
    /// using the locale's month/day pattern (`LOCALE_SMONTHDAY`).
    pub fn month_day(&self) -> Vec<u16> {
        self.date_picture(&month_day_pattern())
    }

    /// A date in words, as [`LocalTime::date_picture`], but with day and month in the user's
    /// order: "dddd, MMMM d, yyyy" is "Thursday, 10 December 2026" where the day comes first.
    pub fn date_words(&self, picture: &str) -> Vec<u16> {
        self.date_picture(&in_order(picture, &month_day_pattern()))
    }

    /// A custom date picture in the user's language: "dddd" weekday, "ddd" abbreviated
    /// weekday, "d" day of month, "MMMM" month (Microsoft Learn: "Day, Month, Year, and Era
    /// Format Pictures").
    pub fn date_picture(&self, picture: &str) -> Vec<u16> {
        let picture = crate::wide(picture);
        format(|buf| {
            // SAFETY: null locale = user default; the picture is NUL-terminated; `self.0` and
            // `buf` outlive the call; null calendar = default.
            unsafe {
                GetDateFormatEx(
                    PCWSTR::null(),
                    ENUM_DATE_FORMATS_FLAGS(0),
                    Some(&self.0),
                    PCWSTR(picture.as_ptr()),
                    buf,
                    PCWSTR::null(),
                )
            }
        })
    }

    fn date_flags(&self, flags: ENUM_DATE_FORMATS_FLAGS) -> Vec<u16> {
        format(|buf| {
            // SAFETY: as above; null calendar = default.
            unsafe {
                GetDateFormatEx(
                    PCWSTR::null(),
                    flags,
                    Some(&self.0),
                    PCWSTR::null(),
                    buf,
                    PCWSTR::null(),
                )
            }
        })
    }
}

/// The user's order of month and day, "MMMM d" or "d MMMM" or the like.
fn month_day_pattern() -> String {
    let pattern = format(|buf| {
        // SAFETY: null locale = user default; the binding passes the buffer length.
        unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SMONTHDAY, buf) }
    });
    match pattern.is_empty() {
        true => "MMMM d".into(),
        false => String::from_utf16_lossy(&pattern),
    }
}

/// A picture of a date in words with its month and day as in `month_day`, and the year after
/// them, if it has one, as it goes with that.
fn in_order(picture: &str, month_day: &str) -> String {
    for (ours, short) in [
        ("MMMM d", false),
        ("d MMMM", false),
        ("MMM d", true),
        ("d MMM", true),
    ] {
        let Some((before, after)) = picture.split_once(ours) else {
            continue;
        };
        let theirs = match short {
            true => month_day.replace("MMMM", "MMM"),
            false => month_day.to_string(),
        };
        let after = match after.trim_start_matches([',', ' ']) {
            "yyyy" if theirs.starts_with('M') => ", yyyy",
            "yyyy" => " yyyy",
            _ => after,
        };
        return format!("{before}{theirs}{after}");
    }
    picture.to_string()
}

/// Runs a "size query, then fill" formatting call. Returns empty on failure.
fn format(mut f: impl FnMut(Option<&mut [u16]>) -> i32) -> Vec<u16> {
    let n = f(None);
    if n <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0u16; n as usize];
    let n = f(Some(&mut buf));
    buf.truncate((n.max(1) - 1) as usize); // drop the terminator
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local time counted as a file time comes out as the same moment as the local time
    /// given by its fields.
    #[test]
    fn local_file_times_become_utc() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Time::SystemTimeToFileTime;
        let fields = SYSTEMTIME {
            wYear: 2026,
            wMonth: 7,
            wDay: 14,
            wHour: 11,
            wMinute: 55,
            ..Default::default()
        };
        let mut ft = FILETIME::default();
        // SAFETY: in and out structs outlive the call.
        unsafe { SystemTimeToFileTime(&fields, &mut ft).unwrap() };
        let naive = u64::from(ft.dwHighDateTime) << 32 | u64::from(ft.dwLowDateTime);
        let utc = file_time_at((2026, 7, 14), (11, 55, 0));
        assert_eq!(local_file_time_to_utc(naive), utc);
        assert!(utc.is_some());
    }

    /// Clocks an hour ahead of UTC, two from `change` on (forward) or the other way round.
    fn zone(change: u64, forward: bool) -> impl Fn(u64) -> Option<u32> {
        move |t: u64| {
            let ahead = if (t >= change) == forward { 7200 } else { 3600 };
            Some(((t + ahead) / 60 % 1440) as u32)
        }
    }

    #[test]
    fn minutes_around_a_change_of_the_clocks() {
        // At 1:00 UTC of a day (its moment 90_000) clocks go from 2:00 to 3:00.
        let change = 86_400 + 3600;
        let spring = zone(change, true);
        let utc = |h: u64, m: u64| 86_400 + h * 3600 + m * 60;
        // 7:00 counted from the evening before is an hour late; it is 7:00 again.
        assert_eq!(at_minute_in(utc(6, 0), 7 * 60, &spring), utc(5, 0));
        // 2:30 is not shown that night: half an hour after the jump, not an hour before it.
        assert_eq!(at_minute_in(utc(1, 30), 150, &spring), utc(1, 30));
        assert_eq!(at_minute_in(utc(0, 30), 150, &spring), utc(1, 30));
        // 1:30 is there, before it.
        assert_eq!(at_minute_in(utc(0, 30), 90, &spring), utc(0, 30));
        // Back in the autumn: 7:00 counted from the evening before is an hour early.
        let autumn = zone(change, false);
        assert_eq!(at_minute_in(utc(5, 0), 7 * 60, &autumn), utc(6, 0));
        assert_eq!(at_minute_in(utc(4, 0), 7 * 60, |_| None), utc(4, 0));
    }

    #[test]
    fn dates_in_words_are_in_the_users_order() {
        for p in ["dddd, MMMM d, yyyy", "dddd, d MMMM yyyy"] {
            assert_eq!(in_order(p, "MMMM d"), "dddd, MMMM d, yyyy");
            assert_eq!(in_order(p, "d MMMM"), "dddd, d MMMM yyyy");
            assert_eq!(in_order(p, "d. MMMM"), "dddd, d. MMMM yyyy");
        }
        assert_eq!(in_order("ddd d MMM", "MMMM d"), "ddd MMM d");
        assert_eq!(in_order("dddd, d MMMM", "MMMM d"), "dddd, MMMM d");
        assert_eq!(in_order("d MMM", "d. MMMM"), "d. MMM");
        // What has no day or no month stays as it is.
        for p in ["MMMM yyyy", "dddd", "yyyy-MM-dd", ""] {
            assert_eq!(in_order(p, "MMMM d"), p);
        }
    }

    #[test]
    fn day_numbers_go_both_ways() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        for n in (-30_000..60_000).step_by(37) {
            let (y, m, d) = date_of(n);
            assert_eq!(day_number(y, m, d), n);
        }
    }

    #[test]
    fn weeks_are_numbered_as_the_language_has_it() {
        use FirstWeek::*;
        // ISO: 2026-12-10 is in week 50, 2027-01-01 still in 2026's week 53.
        assert_eq!(week_number((2026, 12, 10), 1, Most), 50);
        assert_eq!(week_number((2027, 1, 1), 1, Most), 53);
        assert_eq!(week_number((2027, 1, 4), 1, Most), 1);
        // United States: January 1 is in week 1, whatever day it is.
        assert_eq!(week_number((2027, 1, 1), 0, NewYear), 1);
        assert_eq!(week_number((2026, 12, 31), 0, NewYear), 1);
        assert_eq!(week_number((2027, 1, 3), 0, NewYear), 2);
        // The first whole week.
        assert_eq!(week_number((2027, 1, 4), 1, Whole), 1);
        assert_eq!(week_number((2026, 1, 1), 1, Whole), 52);
    }

    #[test]
    fn weekdays_and_month_lengths() {
        assert_eq!(weekday(2026, 12, 7), 1); // a Monday
        assert_eq!(weekday(2000, 1, 1), 6); // a Saturday
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert!(first_day_of_week() < 7);
    }

    #[test]
    fn next_minute_is_within_a_minute() {
        let t = now();
        let ms = t.ms_until_next_minute();
        assert!((1..=60_000).contains(&ms));
        assert!(!t.time_short().is_empty());
        assert!(!t.date_short().is_empty());
        assert!(!t.date_picture("dddd").is_empty());
        let md = String::from_utf16_lossy(&t.month_day());
        assert!(!md.is_empty(), "month_day empty");
    }
}
