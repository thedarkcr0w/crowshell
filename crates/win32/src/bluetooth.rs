//! Bluetooth: the radio's on/off state, the paired devices with whether they are connected,
//! and removing a pairing (WinRT `Windows.Devices.Radios`, `Windows.Devices.Bluetooth`,
//! `Windows.Devices.Enumeration`).
//!
//! Every call here waits for an asynchronous WinRT operation, so call them on a worker thread
//! with a multithreaded apartment ([`crate::com::init_mta`]), never on a window's thread.
//! Pairing a new device needs Windows' own pairing UI; open `ms-settings:bluetooth` for it.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.radios.radio>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothdevice.getdeviceselectorfrompairingstate>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothledevice.getdeviceselectorfrompairingstate>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.enumeration.deviceinformation.findallasync>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.enumeration.deviceinformationpairing.unpairasync>

use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceUnpairingResultStatus};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::core::HSTRING;

/// A paired Bluetooth device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The device's id: pass to [`unpair`].
    pub id: String,
    pub name: String,
    /// `None` when its connection state could not be read.
    pub connected: Option<bool>,
    /// A Bluetooth Low Energy device (most mice, keyboards, controllers and trackers).
    pub low_energy: bool,
}

fn bluetooth_radio() -> crate::Result<Option<Radio>> {
    let radios = Radio::GetRadiosAsync()?.join()?;
    for i in 0..radios.Size()? {
        let r = radios.GetAt(i)?;
        if r.Kind()? == RadioKind::Bluetooth {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// Whether Bluetooth is on; `None` when this PC has no Bluetooth radio.
pub fn radio_on() -> crate::Result<Option<bool>> {
    Ok(match bluetooth_radio()? {
        Some(r) => Some(r.State()? == RadioState::On),
        None => None,
    })
}

/// Turns Bluetooth on or off. Fails when Windows denies it (radio access turned off in
/// Privacy settings, or the radio is switched off in hardware).
pub fn set_radio(on: bool) -> crate::Result<()> {
    let r = bluetooth_radio()?.ok_or_else(crate::Error::empty)?;
    let _ = Radio::RequestAccessAsync()?.join();
    let state = if on { RadioState::On } else { RadioState::Off };
    match r.SetStateAsync(state)?.join()? {
        RadioAccessStatus::Allowed => Ok(()),
        _ => Err(windows::core::Error::new(
            windows::core::HRESULT(0x8007_0005_u32 as i32), // E_ACCESSDENIED
            "Windows didn't allow changing Bluetooth",
        )),
    }
}

/// Paired devices (classic and Low Energy), each listed once, by name.
pub fn paired() -> crate::Result<Vec<Device>> {
    let mut out: Vec<Device> = Vec::new();
    for low_energy in [false, true] {
        let selector = if low_energy {
            BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?
        } else {
            BluetoothDevice::GetDeviceSelectorFromPairingState(true)?
        };
        let found = DeviceInformation::FindAllAsyncAqsFilter(&selector)?.join()?;
        for i in 0..found.Size()? {
            let info = found.GetAt(i)?;
            let id = info.Id()?;
            let name = info.Name()?.to_string_lossy();
            // A dual-mode device shows up in both lists: keep the first.
            if name.is_empty() || out.iter().any(|d| d.name == name) {
                continue;
            }
            let connected = if low_energy {
                BluetoothLEDevice::FromIdAsync(&id)
                    .and_then(|op| op.join())
                    .and_then(|d| d.ConnectionStatus())
                    .ok()
            } else {
                BluetoothDevice::FromIdAsync(&id)
                    .and_then(|op| op.join())
                    .and_then(|d| d.ConnectionStatus())
                    .ok()
            }
            .map(|s| s == BluetoothConnectionStatus::Connected);
            out.push(Device {
                id: id.to_string_lossy(),
                name,
                connected,
                low_energy,
            });
        }
    }
    out.sort_by(|a, b| {
        b.connected
            .unwrap_or(false)
            .cmp(&a.connected.unwrap_or(false))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

/// Removes a pairing ("Remove device"). Returns `false` when Windows did not remove it.
pub fn unpair(id: &str) -> crate::Result<bool> {
    let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?;
    let status = info.Pairing()?.UnpairAsync()?.join()?.Status()?;
    Ok(matches!(
        status,
        DeviceUnpairingResultStatus::Unpaired | DeviceUnpairingResultStatus::AlreadyUnpaired
    ))
}

#[cfg(test)]
mod tests {
    /// Reads the radio and paired devices (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn reads_bluetooth() {
        let _com = crate::com::init_mta().unwrap();
        println!("radio on: {:?}", super::radio_on());
        match super::paired() {
            Ok(v) => {
                for d in v {
                    println!(
                        "  {} connected={:?} le={}",
                        d.name, d.connected, d.low_energy
                    );
                }
            }
            Err(e) => println!("paired: {e}"),
        }
    }
}
