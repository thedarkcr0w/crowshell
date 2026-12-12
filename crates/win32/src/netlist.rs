//! The networks this PC is connected to, as Windows knows them: name, private or public, how
//! far they reach, whether they are metered, and how much went through. Blocks: worker
//! threads with a COM apartment.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netlistmgr/nn-netlistmgr-inetworklistmanager>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netlistmgr/nn-netlistmgr-inetwork>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/netlistmgr/nf-netlistmgr-inetwork-setcategory>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.connectionprofile>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.connectioncost>

use windows::Foundation::DateTime;
use windows::Networking::Connectivity::{
    ConnectionProfile, DataUsageGranularity, NetworkConnectivityLevel, NetworkCostType,
    NetworkInformation, NetworkUsageStates,
};
use windows::Win32::Networking::NetworkListManager::{
    INetwork, INetworkListManager, NLM_CONNECTIVITY, NLM_CONNECTIVITY_IPV4_INTERNET,
    NLM_CONNECTIVITY_IPV6_INTERNET, NLM_ENUM_NETWORK_CONNECTED,
    NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED, NLM_NETWORK_CATEGORY_PRIVATE,
    NLM_NETWORK_CATEGORY_PUBLIC, NetworkListManager,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{BSTR, GUID};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// Others on it don't see this PC.
    Public,
    Private,
    /// A company's.
    Domain,
}

#[derive(Clone, Debug)]
pub struct Network {
    /// For [`set_category`].
    pub id: String,
    pub name: String,
    pub category: Category,
    pub internet: bool,
    /// The adapters it is reached by, as "{...}".
    pub adapters: Vec<String>,
    /// When it was connected, in 100 ns since 1601 (UTC).
    pub since: Option<u64>,
}

/// How far this PC gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Nothing,
    /// The router, perhaps; not the internet.
    Local,
    /// A page where one signs in first (hotels, trains).
    SignIn,
    Internet,
}

/// What went through a network, in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub network: String,
    pub sent: u64,
    pub received: u64,
}

fn manager() -> crate::Result<INetworkListManager> {
    // SAFETY: COM is initialized on this thread; a documented class.
    unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }
}

/// "{...}", as adapters and networks are called.
pub(crate) fn guid_text(g: &GUID) -> String {
    format!("{{{g:?}}}")
}

/// Reads "{...}".
pub(crate) fn guid(s: &str) -> Option<GUID> {
    let hex: String = s.trim_matches(['{', '}']).replace('-', "");
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

fn internet(c: NLM_CONNECTIVITY) -> bool {
    c.0 & (NLM_CONNECTIVITY_IPV4_INTERNET.0 | NLM_CONNECTIVITY_IPV6_INTERNET.0) != 0
}

fn read(n: &INetwork) -> crate::Result<Network> {
    // SAFETY: a live interface on its own thread; out-pointers are locals.
    unsafe {
        let mut adapters = Vec::new();
        if let Ok(all) = n.GetNetworkConnections() {
            loop {
                let mut one = [None];
                if all.Next(&mut one, None).is_err() {
                    break;
                }
                let Some(c) = one[0].take() else { break };
                if let Ok(g) = c.GetAdapterId() {
                    adapters.push(guid_text(&g));
                }
            }
        }
        let (mut a, mut b, mut low, mut high) = (0, 0, 0, 0);
        let since = n
            .GetTimeCreatedAndConnected(&mut a, &mut b, &mut low, &mut high)
            .ok()
            .map(|()| u64::from(high) << 32 | u64::from(low))
            .filter(|t| *t > 0)
            // Counted in local time (as in the network's profile), not UTC: "for 0m" in
            // every zone east of Greenwich, an hour too little or too much west of it.
            .and_then(crate::clock::local_file_time_to_utc);
        Ok(Network {
            id: guid_text(&n.GetNetworkId()?),
            name: String::from_utf16_lossy(&n.GetName()?),
            category: match n.GetCategory()? {
                NLM_NETWORK_CATEGORY_PRIVATE => Category::Private,
                NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => Category::Domain,
                _ => Category::Public,
            },
            internet: n.GetConnectivity().is_ok_and(internet),
            adapters,
            since,
        })
    }
}

/// The connected networks, those with the internet first.
pub fn connected() -> crate::Result<Vec<Network>> {
    let mut out = Vec::new();
    // SAFETY: live interfaces on their own thread; the array is as long as it says.
    unsafe {
        let all = manager()?.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
        loop {
            let mut one = [None];
            if all.Next(&mut one, None).is_err() {
                break;
            }
            let Some(n) = one[0].take() else { break };
            out.extend(read(&n));
        }
    }
    out.sort_by_key(|n| (!n.internet, n.name.to_lowercase()));
    Ok(out)
}

fn network(id: &str) -> crate::Result<INetwork> {
    let id = guid(id).ok_or_else(crate::Error::empty)?;
    // SAFETY: a live interface.
    unsafe { manager()?.GetNetwork(id) }
}

/// Makes a network private or public. Administrators only.
pub fn set_category(id: &str, private: bool) -> crate::Result<()> {
    let to = match private {
        true => NLM_NETWORK_CATEGORY_PRIVATE,
        false => NLM_NETWORK_CATEGORY_PUBLIC,
    };
    // SAFETY: a live interface.
    unsafe { network(id)?.SetCategory(to) }
}

/// Gives a network another name. Administrators only.
pub fn rename(id: &str, name: &str) -> crate::Result<()> {
    // SAFETY: a live interface and a string that outlives the call.
    unsafe { network(id)?.SetName(&BSTR::from(name)) }
}

/// How far this PC gets.
pub fn reach() -> Reach {
    let level = NetworkInformation::GetInternetConnectionProfile()
        .and_then(|p| p.GetNetworkConnectivityLevel());
    match level {
        Ok(NetworkConnectivityLevel::InternetAccess) => Reach::Internet,
        Ok(NetworkConnectivityLevel::ConstrainedInternetAccess) => Reach::SignIn,
        Ok(NetworkConnectivityLevel::LocalAccess) => Reach::Local,
        _ => match connected() {
            Ok(v) if !v.is_empty() => Reach::Local,
            _ => Reach::Nothing,
        },
    }
}

/// Whether the internet connection is metered: programs then hold back. `None` without one.
pub fn metered() -> Option<bool> {
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let kind = p.GetConnectionCost().ok()?.NetworkCostType().ok()?;
    match kind {
        NetworkCostType::Unrestricted => Some(false),
        NetworkCostType::Fixed | NetworkCostType::Variable => Some(true),
        _ => None,
    }
}

fn used(p: &ConnectionProfile, from: DateTime, to: DateTime) -> crate::Result<Usage> {
    // All of it, roaming or not, shared or not.
    let states = NetworkUsageStates::default();
    let all = p
        .GetNetworkUsageAsync(from, to, DataUsageGranularity::Total, states)?
        .join()?;
    let mut u = Usage {
        network: p.ProfileName()?.to_string_lossy(),
        sent: 0,
        received: 0,
    };
    for n in all {
        u.sent += n.BytesSent()?;
        u.received += n.BytesReceived()?;
    }
    Ok(u)
}

/// What went through each network in the last `days`, most first.
pub fn usage(days: u32) -> crate::Result<Vec<Usage>> {
    usage_since(i64::from(days) * 86_400)
}

/// [`usage`], in the last so many seconds.
pub fn usage_since(seconds: i64) -> crate::Result<Vec<Usage>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let to = DateTime::from_unix_secs(now);
    let from = DateTime::from_unix_secs(now - seconds);
    let mut out: Vec<Usage> = Vec::new();
    for p in NetworkInformation::GetConnectionProfiles()? {
        let Ok(u) = used(&p, from, to) else { continue };
        match out.iter_mut().find(|o| o.network == u.network) {
            Some(o) => {
                o.sent += u.sent;
                o.received += u.received;
            }
            None => out.push(u),
        }
    }
    out.retain(|u| u.sent + u.received > 0);
    out.sort_by_key(|u| std::cmp::Reverse(u.sent + u.received));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_are_read_as_they_are_written() {
        let s = "{DCB00C01-570F-4A9B-8D69-199FDBA5723B}";
        assert_eq!(guid_text(&guid(s).unwrap()), s);
        assert_eq!(guid("{nonsense}"), None);
        assert_eq!(guid("€€€€€€€€€€"), None);
    }

    /// Reads only.
    #[test]
    fn reads_the_networks() {
        let _com = crate::com::init_mta().unwrap();
        let v = connected().unwrap();
        assert!(v.iter().all(|n| guid(&n.id).is_some()));
        eprintln!(
            "{} networks, {:?}, metered {:?}",
            v.len(),
            reach(),
            metered()
        );
    }
}
