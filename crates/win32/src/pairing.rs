//! Pairing Bluetooth devices: finding those nearby that are ready for it, and pairing with one,
//! where the caller asks the user what Windows would ask (a PIN that has to match, a PIN to
//! type). Works without Explorer: nothing of Windows' shows.
//!
//! - <https://learn.microsoft.com/en-us/windows/uwp/devices-sensors/pair-devices>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.enumeration.devicewatcher>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.enumeration.deviceinformationcustompairing>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothdevice.getdeviceselectorfrompairingstate>

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationCustomPairing, DeviceInformationUpdate, DevicePairingKinds,
    DevicePairingRequestedEventArgs, DevicePairingResultStatus, DeviceWatcher, DeviceWatcherStatus,
};
use windows::Foundation::TypedEventHandler;
use windows::core::{HSTRING, Ref};

/// A device nearby that is not paired.
#[derive(Clone, Debug)]
pub struct Near {
    pub id: String,
    /// Empty until the device has told its name.
    pub name: String,
    pub low_energy: bool,
    info: DeviceInformation,
}

/// What a [`Search`] sees.
#[derive(Clone, Debug)]
pub enum Seen {
    Found(Near),
    /// The device with this id has a (new) name.
    Named(String, String),
    /// The device with this id went away.
    Gone(String),
    /// Everything that is nearby now was found.
    Done,
}

/// Looks for devices until it is dropped.
pub struct Search {
    watchers: Vec<DeviceWatcher>,
}

impl Search {
    /// `seen` is called on Windows' threads.
    pub fn start(seen: impl Fn(Seen) + Send + Sync + 'static) -> crate::Result<Self> {
        let seen = Arc::new(seen);
        let left = Arc::new(AtomicUsize::new(2));
        let mut s = Self {
            watchers: Vec::new(),
        };
        for low_energy in [false, true] {
            let aqs: HSTRING = if low_energy {
                BluetoothLEDevice::GetDeviceSelectorFromPairingState(false)?
            } else {
                BluetoothDevice::GetDeviceSelectorFromPairingState(false)?
            };
            let w = DeviceInformation::CreateWatcherAqsFilter(&aqs)?;
            // Kept to apply what an update says: the update alone does not tell the name.
            let known: Arc<std::sync::Mutex<Vec<DeviceInformation>>> = Default::default();
            let (f, k) = (seen.clone(), known.clone());
            w.Added(&TypedEventHandler::new(
                move |_, info: Ref<DeviceInformation>| {
                    let info = info.ok()?;
                    if let Ok(mut k) = k.lock() {
                        k.push(info.clone());
                    }
                    f(Seen::Found(Near {
                        id: info.Id()?.to_string_lossy(),
                        name: info.Name()?.to_string_lossy(),
                        low_energy,
                        info: info.clone(),
                    }));
                    Ok(())
                },
            ))?;
            let (f, k) = (seen.clone(), known.clone());
            w.Updated(&TypedEventHandler::new(
                move |_, update: Ref<DeviceInformationUpdate>| {
                    let update = update.ok()?;
                    let id = update.Id()?;
                    let Ok(k) = k.lock() else { return Ok(()) };
                    let Some(d) = k.iter().find(|d| d.Id().is_ok_and(|i| i == id)) else {
                        return Ok(());
                    };
                    let before = d.Name()?;
                    d.Update(update)?;
                    let name = d.Name()?;
                    if name != before {
                        f(Seen::Named(id.to_string_lossy(), name.to_string_lossy()));
                    }
                    Ok(())
                },
            ))?;
            let f = seen.clone();
            w.Removed(&TypedEventHandler::new(
                move |_, update: Ref<DeviceInformationUpdate>| {
                    let update = update.ok()?;
                    f(Seen::Gone(update.Id()?.to_string_lossy()));
                    Ok(())
                },
            ))?;
            let (f, n) = (seen.clone(), left.clone());
            w.EnumerationCompleted(&TypedEventHandler::new(move |_, _| {
                if n.fetch_sub(1, Ordering::SeqCst) == 1 {
                    f(Seen::Done);
                }
                Ok(())
            }))?;
            w.Start()?;
            s.watchers.push(w);
        }
        Ok(s)
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        for w in &self.watchers {
            // Stopping one that is not running is an error.
            if let Ok(s) = w.Status()
                && (s == DeviceWatcherStatus::Started
                    || s == DeviceWatcherStatus::EnumerationCompleted)
            {
                let _ = w.Stop();
            }
        }
    }
}

/// What the device wants from the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wants {
    /// To be paired at all.
    Yes,
    /// The user to check that it shows this PIN too.
    SamePin(String),
    /// The PIN it shows, or came with.
    Pin,
    /// The user to type this PIN on it (as on a keyboard). The answer is not waited for.
    TypeThere(String),
}

/// The user's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    Pin(String),
    No,
}

/// Pairs with a device. `ask` is called on one of Windows' threads and may take its time.
/// Blocks until it is done: worker threads only, in a multithreaded apartment.
pub fn pair(
    device: &Near,
    ask: impl Fn(Wants) -> Answer + Send + Sync + 'static,
) -> Result<(), String> {
    let status = pair_with(device, ask).map_err(|e| e.message())?;
    Err(match status {
        DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired => {
            return Ok(());
        }
        DevicePairingResultStatus::NotReadyToPair => "it is not ready: put it in pairing mode",
        DevicePairingResultStatus::ConnectionRejected => "it refused",
        DevicePairingResultStatus::TooManyConnections => "it is connected to too many devices",
        DevicePairingResultStatus::AuthenticationTimeout => "it took too long",
        DevicePairingResultStatus::AuthenticationFailure
        | DevicePairingResultStatus::InvalidCeremonyData => "the PIN was not right",
        DevicePairingResultStatus::NoSupportedProfiles => "Windows can do nothing with it",
        DevicePairingResultStatus::PairingCanceled
        | DevicePairingResultStatus::RejectedByHandler => "it was cancelled",
        DevicePairingResultStatus::OperationAlreadyInProgress => "it is being paired already",
        DevicePairingResultStatus::RemoteDeviceHasAssociation => {
            "it remembers another pairing: reset it first"
        }
        DevicePairingResultStatus::AccessDenied
        | DevicePairingResultStatus::AuthenticationNotAllowed => "Windows doesn't allow it",
        _ => "it didn't answer; put it in pairing mode and try again",
    }
    .into())
}

fn pair_with(
    device: &Near,
    ask: impl Fn(Wants) -> Answer + Send + Sync + 'static,
) -> crate::Result<DevicePairingResultStatus> {
    let custom: DeviceInformationCustomPairing = device.info.Pairing()?.Custom()?;
    let token = custom.PairingRequested(&TypedEventHandler::new(
        move |_, args: Ref<DevicePairingRequestedEventArgs>| {
            let args = args.ok()?;
            let wait = args.GetDeferral()?;
            let pin = || args.Pin().map(|p| p.to_string_lossy()).unwrap_or_default();
            let done = match args.PairingKind()? {
                DevicePairingKinds::DisplayPin => {
                    ask(Wants::TypeThere(pin()));
                    args.Accept()
                }
                DevicePairingKinds::ProvidePin => match ask(Wants::Pin) {
                    Answer::Pin(p) => args.AcceptWithPin(&HSTRING::from(p)),
                    _ => Ok(()), // not accepted: refused
                },
                kind => {
                    let wants = match kind {
                        DevicePairingKinds::ConfirmPinMatch => Wants::SamePin(pin()),
                        _ => Wants::Yes,
                    };
                    match ask(wants) {
                        Answer::No => Ok(()),
                        _ => args.Accept(),
                    }
                }
            };
            wait.Complete()?;
            done
        },
    ))?;
    let kinds = DevicePairingKinds::ConfirmOnly
        | DevicePairingKinds::DisplayPin
        | DevicePairingKinds::ProvidePin
        | DevicePairingKinds::ConfirmPinMatch;
    let result = custom.PairAsync(kinds).and_then(|op| op.join());
    let _ = custom.RemovePairingRequested(token);
    result?.Status()
}
