//! This PC's name, description and workgroup, and how it started.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-setcomputernameexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmserver/nf-lmserver-netserversetinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmjoin/nf-lmjoin-netgetjoininformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lmjoin/nf-lmjoin-netjoindomain>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics>

use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::NetworkManagement::NetManagement::{
    NET_JOIN_DOMAIN_JOIN_OPTIONS, NETSETUP_JOIN_STATUS, NetApiBufferFree, NetGetJoinInformation,
    NetJoinDomain, NetServerGetInfo, NetServerSetInfo, NetSetupDomainName, NetSetupWorkgroupName,
    SERVER_INFO_101, SERVER_INFO_1005,
};
use windows::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, SetComputerNameExW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CLEANBOOT};
use windows::core::{PCWSTR, PWSTR};

use crate::registry::{self, Key, Root};

fn check(code: u32) -> crate::Result<()> {
    match code {
        0 => Ok(()),
        e => Err(WIN32_ERROR(e).to_hresult().into()),
    }
}

/// What the PC is a member of.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Group {
    Workgroup(String),
    Domain(String),
    /// Windows doesn't say.
    Unknown,
}

pub fn group() -> Group {
    let mut name = PWSTR::null();
    let mut status = NETSETUP_JOIN_STATUS::default();
    // SAFETY: this computer; on success the name is the API's, read once and freed once.
    unsafe {
        if NetGetJoinInformation(PCWSTR::null(), &mut name, &mut status) != 0 || name.is_null() {
            return Group::Unknown;
        }
        let text = name.to_string().unwrap_or_default();
        NetApiBufferFree(Some(name.0 as *const core::ffi::c_void));
        match status {
            s if s == NetSetupDomainName => Group::Domain(text),
            s if s == NetSetupWorkgroupName => Group::Workgroup(text),
            _ => Group::Unknown,
        }
    }
}

/// Makes the PC a member of a workgroup, from its next start on. Needs an administrator.
pub fn set_workgroup(name: &str) -> crate::Result<()> {
    let w = crate::wide(name);
    // SAFETY: NUL-terminated; everything else is left out, as joining a workgroup asks for.
    check(unsafe {
        NetJoinDomain(
            PCWSTR::null(),
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            NET_JOIN_DOMAIN_JOIN_OPTIONS(0),
        )
    })
}

/// What the PC is described as to others on the network; `None`: Windows doesn't say (its
/// Server service is off).
pub fn description() -> Option<String> {
    let mut buf: *mut u8 = core::ptr::null_mut();
    // SAFETY: this computer; on success the buffer holds a SERVER_INFO_101 with its strings,
    // read once and freed once.
    unsafe {
        if NetServerGetInfo(PCWSTR::null(), 101, &mut buf) != 0 || buf.is_null() {
            return None;
        }
        let text = (*buf.cast::<SERVER_INFO_101>()).sv101_comment;
        let text = match text.is_null() {
            true => Some(String::new()),
            false => text.to_string().ok(),
        };
        NetApiBufferFree(Some(buf as *const core::ffi::c_void));
        text
    }
}

/// Needs an administrator.
pub fn set_description(text: &str) -> crate::Result<()> {
    let mut w = crate::wide(text);
    let info = SERVER_INFO_1005 {
        sv1005_comment: PWSTR(w.as_mut_ptr()),
    };
    // SAFETY: the structure this level takes, and the string it points to, outlive the call.
    check(unsafe { NetServerSetInfo(PCWSTR::null(), 1005, (&raw const info).cast(), None) })
}

/// Whether a name is one a PC may have: letters, digits and hyphens, no hyphen at an end, not
/// only digits, at most 15 of them (pure; unit tested).
/// <https://learn.microsoft.com/en-us/troubleshoot/windows-server/active-directory/naming-conventions-for-computer-domain-site-ou>
pub fn name_fits(name: &str) -> Result<(), &'static str> {
    match name {
        "" => Err("Type a name first"),
        n if n.chars().count() > 15 => Err("A name has at most 15 characters"),
        n if !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => {
            Err("A name has only letters, digits and hyphens")
        }
        n if n.starts_with('-') || n.ends_with('-') => Err("A hyphen can't be at an end"),
        n if n.chars().all(|c| c.is_ascii_digit()) => Err("A name can't be only digits"),
        _ => Ok(()),
    }
}

/// Gives the PC another name, from its next start on. Needs an administrator.
pub fn set_name(name: &str) -> crate::Result<()> {
    let w = crate::wide(name);
    // SAFETY: NUL-terminated name.
    unsafe { SetComputerNameExW(ComputerNamePhysicalDnsHostname, PCWSTR(w.as_ptr())) }
}

/// The name it gets at its next start, when that is another one.
pub fn next_name() -> Option<String> {
    let read = |which: &str| {
        let path = format!(r"SYSTEM\CurrentControlSet\Control\ComputerName\{which}");
        let v = registry::value(&Key::new(Root::LocalMachine, &path), "ComputerName").ok()??;
        v.texts().into_iter().next()
    };
    let (now, next) = (read("ActiveComputerName")?, read("ComputerName")?);
    (!now.eq_ignore_ascii_case(&next)).then_some(next)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Start {
    Normal,
    Safe,
    SafeWithNetwork,
}

/// How Windows was started.
pub fn started() -> Start {
    // SAFETY: no pointers.
    match unsafe { GetSystemMetrics(SM_CLEANBOOT) } {
        0 => Start::Normal,
        2 => Start::SafeWithNetwork,
        _ => Start::Safe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_names() {
        assert!(name_fits("VLAD-PC").is_ok() && name_fits("pc1").is_ok());
        for bad in [
            "",
            "-a",
            "a-",
            "123",
            "a b",
            "a_b",
            "sixteencharacter",
            "pc\u{e9}",
        ] {
            assert!(name_fits(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_this_pc() {
        // Whatever it is, reading it does not fail badly.
        let _ = (group(), description(), next_name(), started());
    }
}
