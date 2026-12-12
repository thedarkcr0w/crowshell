//! Time zones: the list Windows knows, the current one, and changing it (and the automatic
//! daylight saving adjustment) for this PC.
//!
//! Windows lets standard users change the time zone (`SeTimeZonePrivilege` is granted to
//! Users by default); the privilege is enabled on this process's token for the call, as the
//! documentation requires. Display names ("(UTC+01:00) Belgrade, Bratislava...") come from the
//! zone's registry key, read only.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-enumdynamictimezoneinformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-getdynamictimezoneinformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-setdynamictimezoneinformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/secauthz/enabling-and-disabling-privileges-in-c-->

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, GetDynamicTimeZoneInformation,
    SetDynamicTimeZoneInformation,
};
use windows::core::{PCWSTR, w};

/// A time zone Windows knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    /// The registry key name ("Central Europe Standard Time"): pass to [`set`].
    pub key: String,
    /// "(UTC+01:00) Belgrade, Bratislava, Budapest, Ljubljana, Prague".
    pub display: String,
    /// Minutes to add to local standard time to get UTC (Windows' `Bias`; UTC+1 is -60).
    pub bias: i32,
}

fn text(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// The "Display" value of a zone's registry key.
fn display_name(key: &str) -> Option<String> {
    let sub = crate::wide(&format!(
        "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Time Zones\\{key}"
    ));
    let mut buf = vec![0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes; read as a string.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            w!("Display"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    (r == ERROR_SUCCESS).then(|| text(&buf[..(len as usize / 2).min(buf.len())]))
}

fn all() -> Vec<DYNAMIC_TIME_ZONE_INFORMATION> {
    let mut out = Vec::new();
    for i in 0.. {
        let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
        // SAFETY: `z` is a valid out-parameter; zones are enumerated until no more.
        if unsafe { EnumDynamicTimeZoneInformation(i, &mut z) } != 0 {
            break;
        }
        out.push(z);
    }
    out
}

/// Every zone, west to east.
pub fn zones() -> Vec<Zone> {
    let mut v: Vec<Zone> = all()
        .iter()
        .map(|z| {
            let key = text(&z.TimeZoneKeyName);
            Zone {
                display: display_name(&key).unwrap_or_else(|| text(&z.StandardName)),
                key,
                bias: z.Bias,
            }
        })
        .collect();
    v.sort_by(|a, b| b.bias.cmp(&a.bias).then_with(|| a.display.cmp(&b.display)));
    v
}

/// The time in one of Windows' time zones, daylight saving included.
pub struct ZoneClock(DYNAMIC_TIME_ZONE_INFORMATION);

impl ZoneClock {
    /// A zone by its key (from [`zones`]); `None` when Windows does not know it.
    pub fn new(key: &str) -> Option<Self> {
        all()
            .into_iter()
            .find(|z| text(&z.TimeZoneKeyName) == key)
            .map(Self)
    }

    pub fn now(&self) -> crate::clock::LocalTime {
        crate::clock::now_in(&self.0).unwrap_or_else(crate::clock::now)
    }

    /// The time there at a moment (seconds since 1970, UTC), with the daylight saving time
    /// of that moment.
    pub fn at(&self, t: u64) -> Option<crate::clock::LocalTime> {
        crate::clock::unix_in(&self.0, t)
    }
}

/// The current zone's key, and whether daylight saving is adjusted automatically.
pub fn current() -> Option<(String, bool)> {
    let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: `z` is a valid out-parameter.
    let r = unsafe { GetDynamicTimeZoneInformation(&mut z) };
    (r != u32::MAX).then(|| (text(&z.TimeZoneKeyName), z.DynamicDaylightTimeDisabled == 0))
}

/// Enables `SeTimeZonePrivilege` on this process's token.
fn enable_privilege() -> crate::Result<()> {
    let mut token = HANDLE::default();
    let mut luid = LUID::default();
    // SAFETY: the token handle is ours and closed once; the privilege structure is complete.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        let r = (|| {
            LookupPrivilegeValueW(PCWSTR::null(), w!("SeTimeZonePrivilege"), &mut luid)?;
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None)?;
            // AdjustTokenPrivileges succeeds even when the privilege was not held.
            match crate::Error::from_thread().code() {
                c if c == windows::Win32::Foundation::ERROR_NOT_ALL_ASSIGNED.to_hresult() => {
                    Err(crate::Error::from_thread())
                }
                _ => Ok(()),
            }
        })();
        let _ = CloseHandle(token);
        r
    }
}

/// Changes the time zone (by key, from [`zones`]) and the automatic daylight saving
/// adjustment.
pub fn set(key: &str, auto_dst: bool) -> crate::Result<()> {
    let mut z = all()
        .into_iter()
        .find(|z| text(&z.TimeZoneKeyName) == key)
        .ok_or_else(crate::Error::empty)?;
    z.DynamicDaylightTimeDisabled = (!auto_dst) as u8;
    enable_privilege()?;
    // SAFETY: a complete zone description from Windows' own list.
    unsafe { SetDynamicTimeZoneInformation(&z) }
}

// --- The internet's time ----------------------------------------------------------------------

/// Where the clock is set from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    /// Not from anywhere.
    Nowhere,
    /// The domain the PC belongs to.
    Domain,
    /// A time server of the internet.
    Server(String),
}

/// Where Windows' time service sets the clock from; `None` when it doesn't say.
/// <https://learn.microsoft.com/en-us/windows-server/networking/windows-time-service/windows-time-service-tools-and-settings>
/// (`Type` and `NtpServer` of the service's parameters)
pub fn source() -> Option<Source> {
    use crate::registry::{Key, Root, value};
    let key = Key::new(
        Root::LocalMachine,
        r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters",
    );
    let text = |name| Some(value(&key, name).ok()??.text());
    Some(match text("Type")?.to_uppercase().as_str() {
        "NOSYNC" => Source::Nowhere,
        "NT5DS" => Source::Domain,
        _ => Source::Server(first_server(&text("NtpServer")?).into()),
    })
}

/// "time.windows.com" of "time.windows.com,0x9 other,0x1".
fn first_server(list: &str) -> &str {
    let first = list.split_whitespace().next().unwrap_or_default();
    first.split(',').next().unwrap_or_default()
}

/// Whether this can be a server's name; nothing else goes into a command line.
pub fn is_server(name: &str) -> bool {
    let fits = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    !name.is_empty() && name.len() <= 253 && name.chars().all(fits) && !name.starts_with(['-', '.'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_time_server() {
        assert_eq!(first_server("time.windows.com,0x9"), "time.windows.com");
        assert_eq!(first_server("a.org,0x1 b.org"), "a.org");
        assert!(is_server("pool.ntp.org") && is_server("192.168.1.1"));
        assert!(!is_server("a b") && !is_server("") && !is_server("x\"/y") && !is_server("-x"));
        eprintln!("{:?}", source());
    }
    /// A moment in a zone, in summer and in winter (reads Windows' zones, changes nothing).
    #[test]
    fn a_moment_elsewhere() {
        let Some(berlin) = ZoneClock::new("W. Europe Standard Time") else {
            return; // a Windows without its zones
        };
        // 2026-07-01 and 2026-01-01, 12:00 UTC.
        let summer = berlin.at(1_782_907_200).unwrap();
        let winter = berlin.at(1_767_268_800).unwrap();
        assert_eq!((summer.month(), summer.day(), summer.hour()), (7, 1, 14));
        assert_eq!(
            (winter.year(), winter.hour(), winter.minute()),
            (2026, 13, 0)
        );
        assert!(berlin.at(u64::MAX).is_none());
    }

    /// Reads the zones and the current one (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn reads_zones() {
        let z = super::zones();
        println!("{} zones; current {:?}", z.len(), super::current());
        for x in z.iter().take(3) {
            println!("  {} [{}] bias {}", x.display, x.key, x.bias);
        }
        assert!(z.len() > 50);
    }
}
