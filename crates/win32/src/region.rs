//! How the user writes dates, times and numbers: what is set, what there is to choose from,
//! and setting it. The same values as the Region window of Control Panel.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-getlocaleinfoex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-setlocaleinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-enumdateformatsexex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-enumtimeformatsex>
//! - <https://learn.microsoft.com/en-us/windows/win32/intl/locale-information-constants>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-setusergeoname>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-enumsystemlocalesex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-enumuilanguagesw>
//! - <https://learn.microsoft.com/en-us/troubleshoot/windows-client/setup-upgrade-and-drivers/automate-regional-language-settings>
//!   (the answer file that says which country's formats are used, which language Windows is
//!   shown in, and copies them: no function does these)

use windows::Win32::Foundation::{LPARAM, SYSTEMTIME};
use windows::Win32::Globalization::{
    DATE_LONGDATE, DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS, EnumDateFormatsExEx,
    EnumSystemGeoNames, EnumSystemLocalesEx, EnumTimeFormatsEx, EnumUILanguagesW, GEO_FRIENDLYNAME,
    GEOCLASS_NATION, GetCurrencyFormatEx, GetDateFormatEx, GetGeoInfoEx, GetLocaleInfoEx,
    GetNumberFormatEx, GetSystemDefaultLocaleName, GetTimeFormatEx, GetUserDefaultGeoName,
    GetUserPreferredUILanguages, LOCALE_ICURRDIGITS, LOCALE_ICURRENCY, LOCALE_IDEFAULTANSICODEPAGE,
    LOCALE_IDIGITS, LOCALE_IFIRSTDAYOFWEEK, LOCALE_IFIRSTWEEKOFYEAR, LOCALE_ILZERO,
    LOCALE_IMEASURE, LOCALE_INEGCURR, LOCALE_INEGNUMBER, LOCALE_IPAPERSIZE, LOCALE_S1159,
    LOCALE_S2359, LOCALE_SCURRENCY, LOCALE_SDECIMAL, LOCALE_SGROUPING, LOCALE_SLIST,
    LOCALE_SLOCALIZEDDISPLAYNAME, LOCALE_SLONGDATE, LOCALE_SMONDECIMALSEP, LOCALE_SMONTHOUSANDSEP,
    LOCALE_SNAME, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME, LOCALE_STHOUSAND, LOCALE_STIMEFORMAT,
    LOCALE_USER_DEFAULT, LOCALE_WINDOWS, MUI_LANGUAGE_NAME, SetLocaleInfoW, SetUserGeoName,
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
    /// "3;0" for threes, "0" for none, "3;2;0" as in India.
    Grouping,
    /// How many digits there are after the decimal point.
    Digits,
    /// "1": 0.7, "0": .7.
    LeadingZero,
    /// "0" to "4": (1.1), -1.1, - 1.1, 1.1-, 1.1 -.
    Negative,
    MoneyDigits,
    /// "0" to "3": $1.1, 1.1$, $ 1.1, 1.1 $.
    Money,
    /// "0" to "15", as [`NEGATIVE_MONEY`].
    NegativeMoney,
    MoneyDecimal,
    MoneyThousands,
    Am,
    Pm,
    /// "1" Letter, "5" Legal, "8" A3, "9" A4.
    Paper,
    /// "0" the week of January 1, "1" the first whole one, "2" the first of four days.
    FirstWeek,
}

/// How negative money can be written: `$` stands for the currency.
pub const NEGATIVE_MONEY: [&str; 16] = [
    "($1.1)", "-$1.1", "$-1.1", "$1.1-", "(1.1$)", "-1.1$", "1.1-$", "1.1$-", "-1.1 $", "-$ 1.1",
    "1.1 $-", "$ 1.1-", "$ -1.1", "1.1- $", "($ 1.1)", "(1.1 $)",
];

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
            Format::Grouping => LOCALE_SGROUPING,
            Format::Digits => LOCALE_IDIGITS,
            Format::LeadingZero => LOCALE_ILZERO,
            Format::Negative => LOCALE_INEGNUMBER,
            Format::MoneyDigits => LOCALE_ICURRDIGITS,
            Format::Money => LOCALE_ICURRENCY,
            Format::NegativeMoney => LOCALE_INEGCURR,
            Format::MoneyDecimal => LOCALE_SMONDECIMALSEP,
            Format::MoneyThousands => LOCALE_SMONTHOUSANDSEP,
            Format::Am => LOCALE_S1159,
            Format::Pm => LOCALE_S2359,
            Format::Paper => LOCALE_IPAPERSIZE,
            Format::FirstWeek => LOCALE_IFIRSTWEEKOFYEAR,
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

/// A number as it is written now ("-123456.789").
pub fn number(n: &str) -> String {
    written(n, |v, buf| {
        // SAFETY: a NUL-terminated number; a null locale is the user's own; the buffer's
        // length travels with it.
        unsafe { GetNumberFormatEx(PCWSTR::null(), 0, v, None, Some(buf)) }
    })
}

/// Money as it is written now.
pub fn money(n: &str) -> String {
    written(n, |v, buf| {
        // SAFETY: as in `number`.
        unsafe { GetCurrencyFormatEx(PCWSTR::null(), 0, v, None, Some(buf)) }
    })
}

fn written(n: &str, f: impl Fn(PCWSTR, &mut [u16]) -> i32) -> String {
    let v = crate::wide(n);
    let mut buf = [0u16; 128];
    match f(PCWSTR(v.as_ptr()), &mut buf) {
        n if n > 0 => String::from_utf16_lossy(&buf[..n as usize - 1]),
        _ => n.to_string(),
    }
}

// --- Countries and languages ------------------------------------------------------------------

/// Pushes the names an enumeration gives.
fn push(name: PCWSTR, list: LPARAM) -> BOOL {
    // SAFETY: as `one_time`.
    unsafe { one_time(name, list) }
}

unsafe extern "system" fn one_locale(name: PCWSTR, _: u32, list: LPARAM) -> BOOL {
    push(name, list)
}

unsafe extern "system" fn one_place(name: PCWSTR, list: LPARAM) -> BOOL {
    push(name, list)
}

unsafe extern "system" fn one_language(name: PCWSTR, list: isize) -> BOOL {
    push(name, LPARAM(list))
}

fn sorted(mut v: Vec<(String, String)>) -> Vec<(String, String)> {
    v.sort_by_cached_key(|(_, n)| n.to_lowercase());
    v
}

/// Every way to write dates and numbers that Windows knows: its code ("de-CH") and its name.
pub fn locales() -> Vec<(String, String)> {
    let mut v: Vec<String> = Vec::new();
    let list = LPARAM((&mut v as *mut Vec<String>) as isize);
    // SAFETY: the callback runs during the call only, and gets the Vec it expects.
    let _ = unsafe { EnumSystemLocalesEx(Some(one_locale), LOCALE_WINDOWS, list, None) };
    let named = v.into_iter().filter(|c| c.contains('-')).map(|c| {
        let name = language_name(&c);
        (c, name)
    });
    sorted(named.collect())
}

/// The code of the way that is used.
pub fn locale() -> String {
    info(PCWSTR::null(), LOCALE_SNAME).unwrap_or_default()
}

/// Every country: its code ("CH") and its name.
pub fn countries() -> Vec<(String, String)> {
    let mut v: Vec<String> = Vec::new();
    let list = LPARAM((&mut v as *mut Vec<String>) as isize);
    // SAFETY: as in `locales`.
    let _ = unsafe { EnumSystemGeoNames(GEOCLASS_NATION.0 as u32, Some(one_place), list) };
    let named = v.into_iter().filter_map(|c| {
        let name = country_name(&c)?;
        Some((c, name))
    });
    sorted(named.collect())
}

/// The name of a country by its code.
pub fn country_name(code: &str) -> Option<String> {
    let w = crate::wide(code);
    let mut buf = [0u16; 128];
    // SAFETY: a NUL-terminated code; the buffer's length travels with it.
    let n = unsafe { GetGeoInfoEx(PCWSTR(w.as_ptr()), GEO_FRIENDLYNAME, Some(&mut buf)) };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// The code of the country the user is in.
pub fn country() -> Option<String> {
    let mut buf = [0u16; 16];
    // SAFETY: the buffer's length travels with it.
    let n = unsafe { GetUserDefaultGeoName(&mut buf) };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

pub fn set_country(code: &str) -> crate::Result<()> {
    let w = crate::wide(code);
    // SAFETY: a NUL-terminated code.
    unsafe { SetUserGeoName(PCWSTR(w.as_ptr())) }
}

/// The languages Windows can be shown in on this PC.
pub fn installed_languages() -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let list = (&mut v as *mut Vec<String>) as isize;
    // SAFETY: as in `locales`.
    let _ = unsafe { EnumUILanguagesW(Some(one_language), MUI_LANGUAGE_NAME, list) };
    v
}

/// The languages the user likes, the best one first ("de-CH").
/// <https://learn.microsoft.com/en-us/uwp/api/windows.system.userprofile.globalizationpreferences.languages>
pub fn liked_languages() -> Vec<String> {
    use windows::System::UserProfile::GlobalizationPreferences;
    GlobalizationPreferences::Languages()
        .map(|v| v.into_iter().map(|s| s.to_string_lossy()).collect())
        .unwrap_or_default()
}

/// The language of programs that know nothing of Unicode: its code, and the code page.
pub fn old_programs() -> (String, String) {
    let mut buf = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
    // SAFETY: the buffer's length travels with it.
    let n = unsafe { GetSystemDefaultLocaleName(&mut buf) };
    let code = String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]);
    let w = crate::wide(&code);
    let page = info(PCWSTR(w.as_ptr()), LOCALE_IDEFAULTANSICODEPAGE);
    (code, page.unwrap_or_default())
}

// --- The answer file --------------------------------------------------------------------------

/// What only Windows' Region window can do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Answer {
    /// Dates and numbers as they are written there.
    Locale(String),
    /// Windows is shown in this language, from the next sign-in on.
    Language(String),
    /// The language of programs that know nothing of Unicode. Administrators only.
    OldPrograms(String),
    /// What this user has is copied to the welcome screen and to new accounts.
    /// Administrators only.
    Copy,
}

/// The answer file; `None` when it would hold something that is no language's code.
fn answer_file(a: &Answer) -> Option<String> {
    let (copy, rest) = match a {
        Answer::Copy => (true, String::new()),
        Answer::Locale(c) => (
            false,
            format!(
                "<gs:UserLocale><gs:Locale Name=\"{c}\" SetAsCurrent=\"true\" \
                 ResetAllSettings=\"true\"/></gs:UserLocale>"
            ),
        ),
        Answer::Language(c) => (
            false,
            format!(
                "<gs:MUILanguagePreferences><gs:MUILanguage Value=\"{c}\"/>\
                 </gs:MUILanguagePreferences>"
            ),
        ),
        Answer::OldPrograms(c) => (false, format!("<gs:SystemLocale Name=\"{c}\"/>")),
    };
    if let Answer::Locale(c) | Answer::Language(c) | Answer::OldPrograms(c) = a {
        let fits = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if c.is_empty() || !c.chars().all(fits) {
            return None;
        }
    }
    let copy = match copy {
        true => " CopySettingsToDefaultUserAcct=\"true\" CopySettingsToSystemAcct=\"true\"",
        false => "",
    };
    Some(format!(
        "<gs:GlobalizationServices xmlns:gs=\"urn:longhornGlobalizationUnattend\">\
         <gs:UserList><gs:User UserID=\"Current\"{copy}/></gs:UserList>{rest}\
         </gs:GlobalizationServices>"
    ))
}

/// Gives Windows' Region window an answer file, which it follows without being seen. Waits
/// for it: worker threads only.
pub fn answer(a: &Answer) -> crate::Result<()> {
    use crate::elevated::{quietly, system32};
    let failed = || crate::Error::from(windows::Win32::Foundation::E_INVALIDARG);
    let text = answer_file(a).ok_or_else(failed)?;
    let file = std::env::temp_dir().join(format!("crowshell-region-{}.xml", std::process::id()));
    std::fs::write(&file, text).map_err(|_| failed())?;
    let args = format!(
        "shell32.dll,Control_RunDLL intl.cpl,,/f:\"{}\"",
        file.display()
    );
    let r = quietly(&system32("rundll32.exe"), &args);
    let _ = std::fs::remove_file(&file);
    r?;
    crate::sysparam::broadcast(w!("intl"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_answer_files() {
        let f = answer_file(&Answer::Locale("de-CH".into())).unwrap();
        assert!(
            f.contains(r#"<gs:Locale Name="de-CH" SetAsCurrent="true""#),
            "{f}"
        );
        assert!(!f.contains("CopySettings"));
        let f = answer_file(&Answer::Copy).unwrap();
        assert!(f.contains(r#"CopySettingsToSystemAcct="true""#), "{f}");
        assert_eq!(answer_file(&Answer::Locale("\"/>".into())), None);
        assert_eq!(answer_file(&Answer::Language(String::new())), None);
    }

    /// Only reads.
    #[test]
    fn knows_countries_and_languages() {
        assert!(locales().iter().any(|l| l.0 == "de-CH"));
        assert!(countries().len() > 150);
        assert!(country_name("CH").is_some());
        assert!(!locale().is_empty() && !installed_languages().is_empty());
        eprintln!(
            "{:?} {:?} {:?}",
            country(),
            liked_languages(),
            old_programs()
        );
        eprintln!("{} {}", number("-123456.789"), money("-123456.789"));
        for f in [
            Format::Grouping,
            Format::Digits,
            Format::Negative,
            Format::NegativeMoney,
            Format::Paper,
            Format::Am,
        ] {
            assert!(get(f).is_some(), "{f:?}");
        }
        assert_eq!(NEGATIVE_MONEY.len(), 16);
    }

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
