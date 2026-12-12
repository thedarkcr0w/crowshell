//! What Windows may learn about the user: the settings of this account that Microsoft
//! documents by their registry values, and what Windows' Security Center says about the
//! antivirus and the firewall (read only).
//!
//! - <https://learn.microsoft.com/en-us/windows/privacy/manage-connections-from-windows-operating-system-components-to-microsoft-services>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wscapi/nf-wscapi-wscgetsecurityproviderhealth>

use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::SecurityCenter::{
    WSC_SECURITY_PROVIDER, WSC_SECURITY_PROVIDER_ANTIVIRUS, WSC_SECURITY_PROVIDER_FIREWALL,
    WSC_SECURITY_PROVIDER_HEALTH, WSC_SECURITY_PROVIDER_HEALTH_GOOD,
    WSC_SECURITY_PROVIDER_HEALTH_NOTMONITORED, WSC_SECURITY_PROVIDER_HEALTH_POOR,
    WSC_SECURITY_PROVIDER_HEALTH_SNOOZE, WSC_SECURITY_PROVIDER_USER_ACCOUNT_CONTROL,
    WscGetSecurityProviderHealth,
};

use crate::sysinfo::reg_dword;
use crate::userreg;

/// Something Windows may do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum May {
    /// Give apps an ID to choose advertising by.
    AdvertisingId,
    /// Tell websites the user's languages.
    Languages,
    /// Note which apps are started.
    AppLaunches,
    /// Note which files are opened: the Recent folder and the programs' jump lists
    /// (`SHAddToRecentDocs` keeps none while it is off).
    Documents,
    /// Send speech to Microsoft to be understood.
    OnlineSpeech,
    /// Learn from what is typed and written.
    Typing,
    /// Ask for the user's opinion.
    Feedback,
    /// Show tips and suggestions in Windows' own Settings.
    Suggestions,
}

struct Value {
    key: &'static str,
    name: &'static str,
    /// The value for yes (`None`: no value at all), and for no.
    yes: Option<u32>,
    no: u32,
}

impl May {
    pub const ALL: [May; 8] = [
        May::AdvertisingId,
        May::Languages,
        May::AppLaunches,
        May::Documents,
        May::OnlineSpeech,
        May::Typing,
        May::Feedback,
        May::Suggestions,
    ];

    fn values(self) -> &'static [Value] {
        const fn v(key: &'static str, name: &'static str, yes: Option<u32>, no: u32) -> Value {
            Value { key, name, yes, no }
        }
        const TYPING: &str = r"Software\Microsoft\InputPersonalization";
        const DELIVERY: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
        match self {
            May::AdvertisingId => {
                const V: [Value; 1] = [v(
                    r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
                    "Enabled",
                    Some(1),
                    0,
                )];
                &V
            }
            May::Languages => {
                const V: [Value; 1] = [v(
                    r"Control Panel\International\User Profile",
                    "HttpAcceptLanguageOptOut",
                    None,
                    1,
                )];
                &V
            }
            May::AppLaunches => {
                const V: [Value; 1] = [v(
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "Start_TrackProgs",
                    Some(1),
                    0,
                )];
                &V
            }
            // What Windows' page "Show recently opened items in Start, Jump Lists and File
            // Explorer" writes; the shell reads it (`windows.storage.dll`, `shell32.dll`),
            // with Explorer or without.
            May::Documents => {
                const V: [Value; 1] = [v(
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
                    "Start_TrackDocs",
                    Some(1),
                    0,
                )];
                &V
            }
            May::OnlineSpeech => {
                const V: [Value; 1] = [v(
                    r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
                    "HasAccepted",
                    Some(1),
                    0,
                )];
                &V
            }
            May::Typing => {
                const V: [Value; 2] = [
                    v(TYPING, "RestrictImplicitTextCollection", Some(0), 1),
                    v(TYPING, "RestrictImplicitInkCollection", Some(0), 1),
                ];
                &V
            }
            May::Feedback => {
                const V: [Value; 1] = [v(
                    r"Software\Microsoft\Siuf\Rules",
                    "NumberOfSIUFInPeriod",
                    None,
                    0,
                )];
                &V
            }
            May::Suggestions => {
                const V: [Value; 3] = [
                    v(DELIVERY, "SubscribedContent-338393Enabled", Some(1), 0),
                    v(DELIVERY, "SubscribedContent-353694Enabled", Some(1), 0),
                    v(DELIVERY, "SubscribedContent-353696Enabled", Some(1), 0),
                ];
                &V
            }
        }
    }

    /// Whether Windows may. Where nothing was ever set it may, except to send speech.
    pub fn allowed(self) -> bool {
        let no = |v: &Value| match reg_dword(HKEY_CURRENT_USER, v.key, v.name) {
            Some(now) => now == v.no,
            None => self == May::OnlineSpeech,
        };
        !self.values().iter().all(no)
    }

    pub fn allow(self, yes: bool) -> crate::Result<()> {
        for v in self.values() {
            match (yes, v.yes) {
                (false, _) => userreg::set_dword(v.key, v.name, v.no)?,
                (true, Some(n)) => userreg::set_dword(v.key, v.name, n)?,
                (true, None) => userreg::delete(v.key, v.name)?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Guard {
    Antivirus,
    Firewall,
    /// Windows asking before a program gets an administrator's rights.
    Prompts,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Health {
    Good,
    /// Off, or out of date.
    Poor,
    /// Off for a while.
    Snoozed,
    NotWatched,
}

/// What Security Center says; an error when it does not run.
pub fn health(g: Guard) -> crate::Result<Health> {
    let provider: WSC_SECURITY_PROVIDER = match g {
        Guard::Antivirus => WSC_SECURITY_PROVIDER_ANTIVIRUS,
        Guard::Firewall => WSC_SECURITY_PROVIDER_FIREWALL,
        Guard::Prompts => WSC_SECURITY_PROVIDER_USER_ACCOUNT_CONTROL,
    };
    let mut h = WSC_SECURITY_PROVIDER_HEALTH::default();
    // SAFETY: an out-pointer to a local.
    unsafe { WscGetSecurityProviderHealth(provider.0 as u32, &mut h)? };
    Ok(match h {
        WSC_SECURITY_PROVIDER_HEALTH_GOOD => Health::Good,
        WSC_SECURITY_PROVIDER_HEALTH_POOR => Health::Poor,
        WSC_SECURITY_PROVIDER_HEALTH_SNOOZE => Health::Snoozed,
        WSC_SECURITY_PROVIDER_HEALTH_NOTMONITORED => Health::NotWatched,
        _ => Health::NotWatched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads only.
    #[test]
    fn reads_what_is_allowed() {
        for m in May::ALL {
            println!("{m:?}: {}", m.allowed());
        }
        println!("{:?}", health(Guard::Antivirus));
    }
}
