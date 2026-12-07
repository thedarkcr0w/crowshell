//! Internet connection status, with change notifications (WinRT `NetworkInformation`).
//!
//! Microsoft Learn: `NetworkInformation.GetInternetConnectionProfile`,
//! `NetworkInformation.NetworkStatusChanged`, `ConnectionProfile` (`GetNetworkConnectivityLevel`,
//! `IsWlanConnectionProfile`, `GetSignalBars`, `ProfileName`).

use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler,
};

use crate::Win;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Wi-Fi with signal bars (0..=5) when known.
    Wifi(Option<u8>),
    Cellular,
    Ethernet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub kind: Kind,
    /// Network name (the SSID for Wi-Fi).
    pub name: String,
    /// Internet reachable, as opposed to local or captive-portal access only.
    pub internet: bool,
}

/// The connection Windows uses for the internet, or `None` when there is none (offline).
pub fn current() -> Option<Status> {
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let level = p.GetNetworkConnectivityLevel().ok()?;
    if level == NetworkConnectivityLevel::None {
        return None;
    }
    let kind = if p.IsWlanConnectionProfile().unwrap_or(false) {
        Kind::Wifi(p.GetSignalBars().ok().and_then(|b| b.Value().ok()))
    } else if p.IsWwanConnectionProfile().unwrap_or(false) {
        Kind::Cellular
    } else {
        Kind::Ethernet
    };
    Some(Status {
        kind,
        name: p
            .ProfileName()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        internet: level == NetworkConnectivityLevel::InternetAccess,
    })
}

/// Posts `msg` to a window whenever network status changes. Unregisters on drop.
pub struct Watch {
    token: i64,
}

impl Watch {
    pub fn start(win: Win, msg: u32) -> crate::Result<Self> {
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            win.post(msg, 0, 0);
            Ok(())
        });
        Ok(Self {
            token: NetworkInformation::NetworkStatusChanged(&handler)?,
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(self.token);
    }
}
