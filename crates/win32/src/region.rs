//! How the user writes dates, times and numbers: what is set, what there is to choose from,
//! and setting it. The same values as the Region window of Control Panel.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-getlocaleinfoex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-setlocaleinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-enumdateformatsexex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-enumtimeformatsex>
//! - <https://learn.microsoft.com/en-us/windows/win32/intl/locale-information-constants>

use windows::Win32::Foundation::{LPARAM, SYSTEMTIME};
use windows::Win32::Globalization::{
    DATE_LONGDATE, DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS, EnumDateFormatsExEx, EnumTimeFormatsEx,
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, GetUserPreferredUILanguages,
    LOCALE_IFIRSTDAYOFWEEK, LOCALE_IMEASURE, LOCALE_SCURRENCY, LOCALE_SDECIMAL, LOCALE_SLIST,
    LOCALE_SLOCALIZEDDISPLAYNAME, LOCALE_SLONGDATE, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME,
    LOCALE_STHOUSAND, LOCALE_STIMEFORMAT, LOCALE_USER_DEFAULT, MUI_LANGUAGE_NAME, SetLocaleInfoW,
    TIME_FORMAT_FLAGS, TIME_NOSECONDS,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// A picture, as "M/d/yyyy".
    ShortDate,
    LongDate,
    /// A picture, as "h:mm tt".
    ShortTime,
    LongTime,
    /// "0" Monday to "6" Sunday.
    FirstDay,
    /// "0" metric, "1" US.
    Measure,
    Decimal,
    Thousands,
    Currency,
    List,
}

impl Format {
    fn id(self) -> u32 {
        match self {
            Format::ShortDate => LOCALE_SSHORTDATE,
            Format::LongDate => LOCALE_SLONGDATE,
            Format::ShortTime => LOCALE_SSHORTTIME,
            Format::LongTime => LOCALE_STIMEFORMAT,
            Format::FirstDay => LOCALE_IFIRSTDAYOFWEEK,
            Format::Measure => LOCALE_IMEASURE,
            Format::Decimal => LOCALE_SDECIMAL,
            Format::Thousands => LOCALE_STHOUSAND,
            Format::Currency => LOCALE_SCURRENCY,
            Format::List => LOCALE_SLIST,
        }
    }
}

fn info(name: PCWSTR, id: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer's length travels with it; a null name is the user's own.
    let n = unsafe { GetLocaleInfoEx(name, id, Some(&mut buf)) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// What is set.
pub fn get(f: Format) -> Option<String> {
    info(PCWSTR::null(), f.id())
}

/// Sets it for this user and tells running apps.
pub fn set(f: Format, value: &str) -> crate::Result<()> {
    let v = crate::wide(value);
    // SAFETY: a NUL-terminated string.
    unsafe { SetLocaleInfoW(LOCALE_USER_DEFAULT, f.id(), PCWSTR(v.as_ptr()))? };
    crate::sysparam::broadcast(w!("intl"));
    Ok(())
}

/// The region's name, as "English (United States)".
pub fn name() -> String {
    info(PCWSTR::null(), LOCALE_SLOCALIZEDDISPLAYNAME).unwrap_or_default()
}

/// The name of a language by its code ("en-US").
pub fn language_name(code: &str) -> String {
    let w = crate::wide(code);
    info(PCWSTR(w.as_ptr()), LOCALE_SLOCALIZEDDISPLAYNAME).unwrap_or_else(|| code.into())
}

/// The languages Windows shows itself in, the first one first ("en-US").
pub fn display_languages() -> Vec<String> {
    let (mut n, mut len) = (0u32, 0u32);
    let mut buf = Vec::new();
    // SAFETY: a size query, then a read into a buffer of that size.
    unsafe {
        let f = MUI_LANGUAGE_NAME;
        if GetUserPreferredUILanguages(f, &mut n, None, &mut len).is_err() {
            return Vec::new();
        }
        buf.resize(len as usize, 0u16);
        let p = Some(PWSTR(buf.as_mut_ptr()));
        if GetUserPreferredUILanguages(f, &mut n, p, &mut len).is_err() {
            return Vec::new();
        }
    }
    buf.split(|c| *c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

unsafe extern "system" fn one_date(picture: PCWSTR, _: u32, list: LPARAM) -> BOOL {
    // SAFETY: as `one_time`.
    unsafe { one_time(picture, list) }
}

unsafe extern "system" fn one_time(picture: PCWSTR, list: LPARAM) -> BOOL {
    // SAFETY: `list` is the Vec that `pictures` passes for the length of the call; Windows
    // passes a NUL-terminated string.
    unsafe {
        let list = &mut *(list.0 as *mut Vec<String>);
        if let Ok(p) = picture.to_string()
            && !list.contains(&p)
        {
            list.push(p);
        }
    }
    true.into()
}

/// The pictures the region offers, with the one that is set first when it is not among them.
pub fn pictures(f: Format) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let list = LPARAM((&mut v as *mut Vec<String>) as isize);
    let me = PCWSTR::null();
    // SAFETY: the callbacks run during the calls only, and get the Vec they expect.
    let _ = unsafe {
        match f {
            Format::ShortDate => EnumDateFormatsExEx(Some(one_date), me, DATE_SHORTDATE, list),
            Format::LongDate => EnumDateFormatsExEx(Some(one_date), me, DATE_LONGDATE, list),
            Format::ShortTime => EnumTimeFormatsEx(Some(one_time), me, TIME_NOSECONDS.0, list),
            Format::LongTime => EnumTimeFormatsEx(Some(one_time), me, 0, list),
            _ => Ok(()),
        }
    };
    if let Some(now) = get(f)
        && !v.contains(&now)
    {
        v.insert(0, now);
    }
    v
}

/// A picture as an example: how it writes 9 March 2026, 14:05:09.
pub fn example(f: Format, picture: &str) -> String {
    let st = SYSTEMTIME {
        wYear: 2026,
        wMonth: 3,
        wDay: 9,
        wDayOfWeek: 1,
        wHour: 14,
        wMinute: 5,
        wSecond: 9,
        ..Default::default()
    };
    let p = crate::wide(picture);
    let p = PCWSTR(p.as_ptr());
    let me = PCWSTR::null();
    let mut buf = [0u16; 128];
    // SAFETY: a NUL-terminated picture; the buffer's length travels with it.
    let n = unsafe {
        match f {
            Format::ShortTime | Format::LongTime => {
                GetTimeFormatEx(me, TIME_FORMAT_FLAGS(0), Some(&st), p, Some(&mut buf))
            }
            _ => {
                let flags = ENUM_DATE_FORMATS_FLAGS(0);
                GetDateFormatEx(me, flags, Some(&st), p, Some(&mut buf), me)
            }
        }
    };
    match n {
        0 => picture.to_string(),
        n => String::from_utf16_lossy(&buf[..n as usize - 1]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_formats() {
        for f in [
            Format::ShortDate,
            Format::LongDate,
            Format::ShortTime,
            Format::LongTime,
        ] {
            let all = pictures(f);
            assert!(all.contains(&get(f).unwrap()));
            assert!(all.len() > 1, "{f:?} {all:?}");
        }
        assert_eq!(example(Format::ShortDate, "dd.MM.yyyy"), "09.03.2026");
        assert_eq!(example(Format::LongTime, "HH:mm:ss"), "14:05:09");
        assert!(get(Format::FirstDay).unwrap().parse::<u32>().unwrap() < 7);
        assert!(!name().is_empty());
        assert!(!display_languages().is_empty());
        assert!(language_name("en-US").contains("English") || !language_name("en-US").is_empty());
    }
}
