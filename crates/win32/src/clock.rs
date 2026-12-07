//! Local time, formatted with the user's locale settings (`GetTimeFormatEx`,
//! `GetDateFormatEx` with `LOCALE_NAME_USER_DEFAULT`).

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx,
    LOCALE_SMONTHDAY, TIME_NOSECONDS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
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

pub fn now() -> LocalTime {
    // SAFETY: no arguments; returns the structure by value.
    LocalTime(unsafe { GetLocalTime() })
}

impl LocalTime {
    /// Milliseconds until the next minute boundary, for a one-shot clock timer.
    pub fn ms_until_next_minute(&self) -> u32 {
        let into = self.0.wSecond as u32 * 1000 + self.0.wMilliseconds as u32;
        60_000u32.saturating_sub(into).max(1)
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

    /// Short date, for example "07/12/2026". UTF-16, no terminator.
    pub fn date_short(&self) -> Vec<u16> {
        self.date_flags(DATE_SHORTDATE)
    }

    /// Month and day in the user's locale order, for example "December 7" or "7 December",
    /// using the locale's month/day pattern (`LOCALE_SMONTHDAY`).
    pub fn month_day(&self) -> Vec<u16> {
        let pattern = format(|buf| {
            // SAFETY: null locale = user default; the binding passes the buffer length.
            unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SMONTHDAY, buf) }
        });
        let pattern = String::from_utf16_lossy(&pattern);
        self.date_picture(if pattern.is_empty() {
            "MMMM d"
        } else {
            &pattern
        })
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
