//! Sharing this PC's internet connection over Wi-Fi (the mobile hotspot), and every radio of
//! the PC at once (airplane mode, as far as programs may do it). Blocks: worker threads in a
//! multithreaded apartment only.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringaccesspointconfiguration>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.radios.radio>

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringCapability, TetheringOperationStatus,
    TetheringOperationalState,
};
use windows::core::HSTRING;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Hotspot {
    pub on: bool,
    pub name: String,
    pub password: String,
    /// How many use it, and how many may.
    pub clients: u32,
    pub most: u32,
}

fn manager() -> Result<NetworkOperatorTetheringManager, String> {
    let said = |e: crate::Error| e.message();
    let profile = NetworkInformation::GetInternetConnectionProfile()
        .map_err(|_| "This PC has no internet connection to share".to_string())?;
    let can =
        NetworkOperatorTetheringManager::GetTetheringCapabilityFromConnectionProfile(&profile)
            .map_err(said)?;
    match can {
        TetheringCapability::Enabled => {
            NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).map_err(said)
        }
        TetheringCapability::DisabledByHardwareLimitation => {
            Err("This PC's Wi-Fi can't do it".into())
        }
        TetheringCapability::DisabledByGroupPolicy => {
            Err("A rule of your organization doesn't allow it".into())
        }
        TetheringCapability::DisabledByOperator => Err("Your mobile operator doesn't".into()),
        TetheringCapability::DisabledBySku => Err("This Windows can't do it".into()),
        _ => Err("Windows doesn't allow it, and doesn't say why".into()),
    }
}

/// The hotspot. Asking starts Windows' service for it.
pub fn read() -> Result<Hotspot, String> {
    let m = manager()?;
    let get = || -> crate::Result<Hotspot> {
        let c = m.GetCurrentAccessPointConfiguration()?;
        Ok(Hotspot {
            on: m.TetheringOperationalState()? == TetheringOperationalState::On,
            name: c.Ssid()?.to_string_lossy(),
            password: c.Passphrase()?.to_string_lossy(),
            clients: m.ClientCount().unwrap_or(0),
            most: m.MaxClientCount().unwrap_or(0),
        })
    };
    get().map_err(|e| e.message())
}

/// Turns the hotspot on or off.
pub fn turn(on: bool) -> Result<(), String> {
    let m = manager()?;
    let run = || match on {
        true => m.StartTetheringAsync()?.join()?.Status(),
        false => m.StopTetheringAsync()?.join()?.Status(),
    };
    match run().map_err(|e| e.message())? {
        TetheringOperationStatus::Success | TetheringOperationStatus::AlreadyOn => Ok(()),
        TetheringOperationStatus::WiFiDeviceOff => Err("Wi-Fi is off".into()),
        TetheringOperationStatus::BluetoothDeviceOff => Err("Bluetooth is off".into()),
        TetheringOperationStatus::OperationInProgress => Err("It is at it already".into()),
        TetheringOperationStatus::NetworkLimitedConnectivity => {
            Err("The connection doesn't reach the internet".into())
        }
        TetheringOperationStatus::RadioRestriction | TetheringOperationStatus::BandInterference => {
            Err("The radio can't do it on this band here".into())
        }
        s => Err(format!("Windows didn't do it ({})", s.0)),
    }
}

/// Whether a hotspot may have that name and password; `Err` says what is wrong.
pub fn check(name: &str, password: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > 32 {
        return Err("The name has 1 to 32 characters".into());
    }
    let plain = password.chars().all(|c| (' '..='~').contains(&c));
    match (8..=63).contains(&password.len()) && plain {
        true => Ok(()),
        false => Err("The password has 8 to 63 plain letters, digits and signs".into()),
    }
}

/// Gives the hotspot a name and a password.
pub fn set(name: &str, password: &str) -> Result<(), String> {
    check(name, password)?;
    let m = manager()?;
    let run = || -> crate::Result<()> {
        let c = m.GetCurrentAccessPointConfiguration()?;
        c.SetSsid(&HSTRING::from(name.trim()))?;
        c.SetPassphrase(&HSTRING::from(password))?;
        m.ConfigureAccessPointAsync(&c)?.join()
    };
    run().map_err(|e| e.message())
}

/// A radio of this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waves {
    pub name: &'static str,
    pub on: bool,
}

fn name(k: RadioKind) -> &'static str {
    match k {
        RadioKind::WiFi => "Wi-Fi",
        RadioKind::Bluetooth => "Bluetooth",
        RadioKind::MobileBroadband => "Mobile",
        RadioKind::FM => "FM radio",
        _ => "Another radio",
    }
}

fn radios() -> crate::Result<Vec<Radio>> {
    Ok(Radio::GetRadiosAsync()?.join()?.into_iter().collect())
}

/// The radios, each kind once.
pub fn all_radios() -> crate::Result<Vec<Waves>> {
    let mut v: Vec<Waves> = Vec::new();
    for r in radios()? {
        let name = name(r.Kind()?);
        let on = r.State()? == RadioState::On;
        match v.iter_mut().find(|w| w.name == name) {
            Some(w) => w.on |= on,
            None => v.push(Waves { name, on }),
        }
    }
    Ok(v)
}

/// Turns the radios of these names ([`Waves::name`]) on or off; none: every one.
pub fn turn_radios(on: bool, which: &[&str]) -> crate::Result<()> {
    let _ = Radio::RequestAccessAsync()?.join();
    let state = if on { RadioState::On } else { RadioState::Off };
    let mut denied = false;
    for r in radios()? {
        let meant = which.is_empty() || which.contains(&name(r.Kind()?));
        if meant && r.State()? != state {
            denied |= r.SetStateAsync(state)?.join()? != RadioAccessStatus::Allowed;
        }
    }
    match denied {
        false => Ok(()),
        true => Err(crate::Error::new(
            windows::core::HRESULT(0x8007_0005_u32 as i32), // E_ACCESSDENIED
            "Windows didn't allow it for all of them",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_passwords_of_hotspots() {
        assert!(check("Crow's Nest", "hunter2hunter2").is_ok());
        assert!(check("", "hunter2hunter2").is_err());
        assert!(check("x", "short").is_err() && check("x", "längeres Wort").is_err());
        assert!(check(&"x".repeat(33), "hunter2hunter2").is_err());
    }

    /// Reads only.
    #[test]
    fn reads_the_radios() {
        let _com = crate::com::init_mta().unwrap();
        eprintln!("{:?}", all_radios());
    }
}
