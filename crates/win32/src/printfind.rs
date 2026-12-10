//! Printers nearby that are not added yet: those that announce themselves on the network by
//! DNS-SD (Bonjour), which have an address, and those that speak WSD, which Windows can pair
//! with and then installs by itself.
//!
//! - <https://learn.microsoft.com/en-us/windows/uwp/devices-sensors/enumerate-devices-over-a-network>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.devices.enumeration.deviceinformationpairing>

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationKind, DevicePairingResultStatus, DeviceWatcher,
    DeviceWatcherStatus,
};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::core::{Array, HSTRING, Interface, Ref};
use windows_collections::IIterable;

/// A printer that was found.
#[derive(Clone, Debug)]
pub struct Found {
    pub id: String,
    pub name: String,
    /// What it says it is ("HP LaserJet 400"); empty when it doesn't.
    pub model: String,
    /// Its address on the network, for a port of its own.
    pub address: Option<String>,
    /// What it understands: "application/postscript,image/urf".
    pub languages: String,
    /// Windows can add it.
    pair: Option<DeviceInformation>,
}

impl Found {
    /// Windows can add it by itself ([`add`]).
    pub fn pairs(&self) -> bool {
        self.pair.is_some()
    }
}

pub enum Seen {
    Found(Found),
    /// Everything that is there now was found.
    Done,
}

/// Looks for printers until it is dropped.
pub struct Search(Vec<DeviceWatcher>);

const IP: &str = "System.Devices.IpAddress";
const HOST: &str = "System.Devices.Dnssd.HostName";
const TEXT: &str = "System.Devices.Dnssd.TextAttributes";
const INSTANCE: &str = "System.Devices.Dnssd.InstanceName";
const KINDS: &str = "System.Devices.Aep.Category";

/// What is asked for: a query, the kind of thing it finds, and what is to be read of each.
fn queries() -> Vec<(String, DeviceInformationKind, &'static [&'static str])> {
    let mut all: Vec<(String, DeviceInformationKind, &'static [&'static str])> = [
        "_ipp._tcp",
        "_pdl-datastream._tcp",
    ]
    .iter()
    .map(|service| {
        let q = format!(
            "System.Devices.AepService.ProtocolId:={{4526e8c1-8aac-4153-9b16-55e86ada0e54}} AND \
             System.Devices.Dnssd.Domain:=\"local\" AND \
             System.Devices.Dnssd.ServiceName:=\"{service}\""
        );
        let read: &'static [&'static str] = &[IP, HOST, TEXT, INSTANCE];
        (q, DeviceInformationKind::AssociationEndpointService, read)
    })
    .collect();
    all.push((
        "System.Devices.Aep.ProtocolId:=\"{782232aa-a2f9-4993-971b-aedc551346b0}\"".into(),
        DeviceInformationKind::AssociationEndpoint,
        &[KINDS, "System.Devices.Aep.CanPair"],
    ));
    all
}

/// A property that is a text or a list of them.
fn texts(info: &DeviceInformation, key: &str) -> Vec<String> {
    let found = || -> crate::Result<Vec<String>> {
        let v: IPropertyValue = info.Properties()?.Lookup(&HSTRING::from(key))?.cast()?;
        if let Ok(s) = v.GetString() {
            return Ok(vec![s.to_string_lossy()]);
        }
        let mut list = Array::<HSTRING>::new();
        v.GetStringArray(&mut list)?;
        Ok(list.iter().map(|s| s.to_string_lossy()).collect())
    };
    found().unwrap_or_default()
}

/// The value of "key=value" among a service's texts (pure; unit tested).
fn attribute(all: &[String], key: &str) -> String {
    all.iter()
        .filter_map(|t| t.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

fn found(info: &DeviceInformation, service: bool) -> Option<Found> {
    let id = info.Id().ok()?.to_string_lossy();
    let name = info.Name().ok()?.to_string_lossy();
    if service {
        let says = texts(info, TEXT);
        let instance = texts(info, INSTANCE).into_iter().next();
        // A number rather than a name: names ending in ".local" are not found by all.
        let ips = texts(info, IP);
        let v4 = ips.iter().find(|a| !a.contains(':')).cloned();
        let host = texts(info, HOST).into_iter().next();
        return Some(Found {
            id,
            name: instance.filter(|n| !n.is_empty()).unwrap_or(name),
            model: attribute(&says, "ty"),
            address: Some(v4.or(host)?),
            languages: attribute(&says, "pdl"),
            pair: None,
        });
    }
    // Other things speak WSD too: scanners, PCs, projectors.
    let printer = texts(info, KINDS)
        .iter()
        .any(|k| k.to_ascii_lowercase().contains("print"));
    let pairing = info.Pairing().ok()?;
    if !printer || !pairing.CanPair().unwrap_or(false) || pairing.IsPaired().unwrap_or(true) {
        return None;
    }
    Some(Found {
        id,
        name,
        model: String::new(),
        address: None,
        languages: String::new(),
        pair: Some(info.clone()),
    })
}

impl Search {
    /// `seen` is called on Windows' threads.
    pub fn start(seen: impl Fn(Seen) + Send + Sync + 'static) -> crate::Result<Self> {
        let seen = Arc::new(seen);
        let queries = queries();
        let left = Arc::new(AtomicUsize::new(queries.len()));
        let mut s = Self(Vec::new());
        for (query, kind, read) in queries {
            let read: Vec<HSTRING> = read.iter().map(|p| HSTRING::from(*p)).collect();
            let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
                &HSTRING::from(query),
                &IIterable::<HSTRING>::from(read),
                kind,
            )?;
            let service = kind == DeviceInformationKind::AssociationEndpointService;
            let f = seen.clone();
            w.Added(&TypedEventHandler::new(
                move |_, info: Ref<DeviceInformation>| {
                    if let Some(one) = found(info.ok()?, service) {
                        f(Seen::Found(one));
                    }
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
            s.0.push(w);
        }
        Ok(s)
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        for w in &self.0 {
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

/// Lets Windows add a printer it can pair with; it installs what is needed. Blocks: worker
/// threads only.
pub fn add(f: &Found) -> Result<(), String> {
    let pair = || -> crate::Result<DevicePairingResultStatus> {
        let info = f.pair.as_ref().ok_or_else(crate::Error::empty)?;
        info.Pairing()?.PairAsync()?.join()?.Status()
    };
    match pair().map_err(|e| e.message())? {
        DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired => Ok(()),
        DevicePairingResultStatus::AccessDenied => Err("Windows doesn't allow it".into()),
        DevicePairingResultStatus::RequiredHandlerNotRegistered => {
            Err("it asks for a PIN: add it by its address".into())
        }
        _ => Err("it didn't answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_printer_says() {
        let says = ["txtvers=1", "TY=Crow Laser 4 ", "pdl=a,b"].map(String::from);
        assert_eq!(attribute(&says, "ty"), "Crow Laser 4");
        assert_eq!(attribute(&says, "pdl"), "a,b");
        assert_eq!(attribute(&says, "note"), "");
    }

    #[test]
    #[ignore = "asks the network"]
    fn looks_for_printers() {
        let _com = crate::com::init_mta();
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let s = Search::start(move |s| {
            let _ = tx.lock().unwrap().send(match s {
                Seen::Found(f) => Some(f),
                Seen::Done => None,
            });
        })
        .unwrap();
        while let Ok(Some(f)) = rx.recv_timeout(std::time::Duration::from_secs(40)) {
            println!("{f:?}");
        }
        drop(s);
    }
}
