//! How safe this PC is set up to be: how Windows asks before programs change it, what its
//! processor keeps apart, whether programs from the internet are checked, what Windows
//! reports. Read only.
//!
//! - <https://learn.microsoft.com/en-us/windows/security/application-security/application-control/user-account-control/settings-and-configuration>
//! - <https://learn.microsoft.com/en-us/windows/security/hardware-security/enable-virtualization-based-protection-of-code-integrity>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.system.profile.platformdiagnosticsandusagedatasettings>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.datatransfer.clipboard.isroamingenabled>

use windows::ApplicationModel::DataTransfer::Clipboard;
use windows::System::Profile::{
    PlatformDataCollectionLevel, PlatformDiagnosticsAndUsageDataSettings,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

use crate::hw::wmi::Wmi;
use crate::sysinfo::{reg_dword, reg_string};

/// The steps of Windows' "User Account Control".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asks {
    /// Whenever something changes Windows, also the user.
    Always,
    /// When a program does, on a dimmed screen.
    Programs,
    /// The same, without dimming.
    ProgramsUndimmed,
    /// Programs of an administrator's get its rights without asking.
    Never,
    /// Every program of an administrator's has its rights.
    Off,
}

impl Asks {
    /// From the three registry values. (Pure; unit tested.)
    fn of(on: u32, admin: u32, dimmed: u32) -> Self {
        match (on, admin, dimmed) {
            (0, _, _) => Asks::Off,
            (_, 0, _) => Asks::Never,
            (_, 5, 0) => Asks::ProgramsUndimmed,
            (_, 5, _) => Asks::Programs,
            _ => Asks::Always,
        }
    }
}

/// How Windows asks an administrator. Values that are not there mean what Windows does then.
pub fn asks() -> Asks {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
    let value = |name, or| reg_dword(HKEY_LOCAL_MACHINE, KEY, name).unwrap_or(or);
    Asks::of(
        value("EnableLUA", 1),
        value("ConsentPromptBehaviorAdmin", 5),
        value("PromptOnSecureDesktop", 1),
    )
}

/// What the processor keeps apart from Windows itself, so that harmful drivers can't reach it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Isolation {
    /// Only checked code runs as part of Windows (memory integrity).
    pub memory: bool,
    /// It is set to, but doesn't (yet).
    pub memory_wanted: bool,
}

/// Blocks, with COM: worker threads only.
pub fn isolation() -> crate::Result<Isolation> {
    let w = Wmi::connect(r"root\Microsoft\Windows\DeviceGuard")?;
    let rows = w.query(
        "SELECT * FROM Win32_DeviceGuard",
        &["SecurityServicesRunning", "SecurityServicesConfigured"],
    )?;
    let row = rows.first().ok_or_else(crate::Error::empty)?;
    let memory = |i: usize| row[i].list().iter().any(|n| n == "2");
    Ok(Isolation {
        memory: memory(0),
        memory_wanted: memory(1),
    })
}

/// Whether Windows checks programs from the internet before they run (SmartScreen); `None`
/// when it doesn't say. The policy is documented; the value Windows Security sets is not, and
/// is missing where it never was changed.
pub fn checks_downloads() -> Option<bool> {
    const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\System";
    const OWN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer";
    if let Some(n) = reg_dword(HKEY_LOCAL_MACHINE, POLICY, "EnableSmartScreen") {
        return Some(n != 0);
    }
    match reg_string(HKEY_LOCAL_MACHINE, OWN, "SmartScreenEnabled")?.as_str() {
        "Off" => Some(false),
        "Warn" | "Prompt" | "RequireAdmin" | "Block" => Some(true),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reports {
    /// Only what keeps the PC secure.
    Security,
    /// What is needed.
    Required,
    /// More than that, up to what apps and websites were used.
    Optional,
}

/// What Windows may report to Microsoft; `None` when it doesn't say.
pub fn reports() -> Option<Reports> {
    Some(
        match PlatformDiagnosticsAndUsageDataSettings::CollectionLevel().ok()? {
            PlatformDataCollectionLevel::Security => Reports::Security,
            PlatformDataCollectionLevel::Basic => Reports::Required,
            _ => Reports::Optional,
        },
    )
}

/// Whether what is copied goes to the user's other devices.
pub fn copies_travel() -> Option<bool> {
    Clipboard::IsRoamingEnabled().ok()
}

/// Whether a policy keeps Windows from noting what the user does (Timeline).
/// <https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-privacy#enableactivityfeed>
pub fn activity_forbidden() -> bool {
    const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\System";
    reg_dword(HKEY_LOCAL_MACHINE, POLICY, "EnableActivityFeed") == Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps() {
        assert_eq!(Asks::of(1, 2, 1), Asks::Always);
        assert_eq!(Asks::of(1, 5, 1), Asks::Programs);
        assert_eq!(Asks::of(1, 5, 0), Asks::ProgramsUndimmed);
        assert_eq!(Asks::of(1, 0, 1), Asks::Never);
        assert_eq!(Asks::of(0, 5, 1), Asks::Off);
    }

    /// Reads only.
    #[test]
    fn reads_this_pc() {
        let _com = crate::com::init_mta().unwrap();
        println!(
            "{:?} {:?} {:?} {:?} {:?} {}",
            asks(),
            isolation(),
            checks_downloads(),
            reports(),
            copies_travel(),
            activity_forbidden()
        );
    }
}
