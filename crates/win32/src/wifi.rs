//! Wi-Fi through the Native Wifi API (wlanapi.dll): the networks in range, connecting with a
//! saved profile or a new one, disconnecting and forgetting, and the Wi-Fi radio.
//!
//! The calls talk to the WLAN AutoConfig service and can take a moment (a connect returns
//! before it completes; a scan finishes about four seconds later), so callers run them on a
//! worker thread.
//!
//! - WlanOpenHandle: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlanopenhandle>
//! - WlanEnumInterfaces: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlanenuminterfaces>
//! - WlanGetAvailableNetworkList: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlangetavailablenetworklist>
//! - WlanScan: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlanscan>
//! - WlanConnect: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlanconnect>
//! - WlanDisconnect: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlandisconnect>
//! - WlanSetProfile: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlansetprofile>
//! - WlanDeleteProfile: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlandeleteprofile>
//! - WlanGetProfileList: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlangetprofilelist>
//! - Profile schema: <https://learn.microsoft.com/en-us/windows/win32/nativewifi/wlan-profileschema-elements>
//! - Windows.Devices.Radios: <https://learn.microsoft.com/en-us/uwp/api/windows.devices.radios.radio>

pub mod saved;

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::Foundation::{HANDLE, WIN32_ERROR};
use windows::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_OWE, DOT11_AUTH_ALGO_RSNA,
    DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA, DOT11_AUTH_ALGO_WPA_PSK, DOT11_AUTH_ALGO_WPA3,
    DOT11_AUTH_ALGO_WPA3_ENT, DOT11_AUTH_ALGO_WPA3_SAE, DOT11_AUTH_ALGORITHM,
    WLAN_AVAILABLE_NETWORK, WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE,
    WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO,
    WLAN_INTERFACE_INFO_LIST, WLAN_PROFILE_INFO, WLAN_PROFILE_INFO_LIST, WlanCloseHandle,
    WlanConnect, WlanDeleteProfile, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory,
    WlanGetAvailableNetworkList, WlanGetProfileList, WlanOpenHandle, WlanScan, WlanSetProfile,
    dot11_BSS_type_infrastructure, wlan_connection_mode_profile,
};
use windows::core::{GUID, PCWSTR};

/// How a network is secured, as far as joining it is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    /// Opportunistic Wireless Encryption: no password, but encrypted.
    EnhancedOpen,
    WpaPersonal,
    Wpa2Personal,
    Wpa3Personal,
    /// 802.1X (work or school sign-in): joined through Windows' own flow.
    Enterprise,
    /// WEP or something this module does not create profiles for.
    Other,
}

impl Security {
    pub fn label(self) -> &'static str {
        match self {
            Security::Open => "Open",
            Security::EnhancedOpen => "Enhanced Open",
            Security::WpaPersonal => "WPA-Personal",
            Security::Wpa2Personal => "WPA2-Personal",
            Security::Wpa3Personal => "WPA3-Personal",
            Security::Enterprise => "Enterprise",
            Security::Other => "Secured",
        }
    }

    /// Whether joining needs a password typed by the user.
    pub fn needs_password(self) -> bool {
        matches!(
            self,
            Security::WpaPersonal | Security::Wpa2Personal | Security::Wpa3Personal
        )
    }

    fn from_auth(auth: DOT11_AUTH_ALGORITHM, secured: bool) -> Self {
        match auth {
            DOT11_AUTH_ALGO_80211_OPEN if secured => Security::Other, // WEP
            DOT11_AUTH_ALGO_80211_OPEN => Security::Open,
            DOT11_AUTH_ALGO_OWE => Security::EnhancedOpen,
            DOT11_AUTH_ALGO_WPA_PSK => Security::WpaPersonal,
            DOT11_AUTH_ALGO_RSNA_PSK => Security::Wpa2Personal,
            DOT11_AUTH_ALGO_WPA3_SAE => Security::Wpa3Personal,
            DOT11_AUTH_ALGO_WPA
            | DOT11_AUTH_ALGO_RSNA
            | DOT11_AUTH_ALGO_WPA3
            | DOT11_AUTH_ALGO_WPA3_ENT => Security::Enterprise,
            _ => Security::Other,
        }
    }
}

/// A network in range (one entry per name and security, however many access points).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// Signal quality, 0 to 100 (the best access point's).
    pub signal: u32,
    pub security: Security,
    pub connected: bool,
    /// The saved profile's name, when Windows remembers this network.
    pub profile: Option<String>,
    /// Access points seen with this name.
    pub access_points: u32,
}

fn check(r: u32) -> crate::Result<()> {
    if r == 0 {
        Ok(())
    } else {
        Err(WIN32_ERROR(r).to_hresult().into())
    }
}

fn utf16_until_nul(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

/// Frees memory the WLAN API returned.
struct WlanMem(*mut core::ffi::c_void);

impl Drop for WlanMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from a WLAN API call that documents WlanFreeMemory.
            unsafe { WlanFreeMemory(self.0) };
        }
    }
}

/// An open WLAN client handle on the first wireless interface.
pub struct Wifi {
    handle: HANDLE,
    iface: GUID,
    /// The adapter's description ("Qualcomm FastConnect 7800 ...").
    pub adapter: String,
}

impl Drop for Wifi {
    fn drop(&mut self) {
        // SAFETY: the handle came from WlanOpenHandle and is closed once.
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

impl Wifi {
    /// Opens the WLAN API; `None` when this PC has no wireless interface. Fails when the WLAN
    /// AutoConfig service is not running.
    pub fn open() -> crate::Result<Option<Self>> {
        let mut version = 0u32;
        let mut handle = HANDLE::default();
        // SAFETY: out-pointers to locals; version 2 is the API for Vista and later.
        check(unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) })?;
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = core::ptr::null_mut();
        // SAFETY: a valid handle and an out-pointer to a local.
        let r = unsafe { WlanEnumInterfaces(handle, None, &mut list) };
        if r != 0 {
            // SAFETY: the handle is ours and not used again.
            unsafe { WlanCloseHandle(handle, None) };
            return Err(WIN32_ERROR(r).to_hresult().into());
        }
        let _mem = WlanMem(list.cast());
        // SAFETY: on success the API returned a list whose count says how many entries follow
        // the header; the memory stays valid until `_mem` frees it.
        let first: Option<WLAN_INTERFACE_INFO> = unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let items = core::ptr::addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            (n > 0).then(|| *items)
        };
        match first {
            Some(info) => Ok(Some(Self {
                handle,
                iface: info.InterfaceGuid,
                adapter: utf16_until_nul(&info.strInterfaceDescription),
            })),
            None => {
                // SAFETY: as above.
                unsafe { WlanCloseHandle(handle, None) };
                Ok(None)
            }
        }
    }

    /// The networks in range, the connected one first, then by signal.
    pub fn networks(&self) -> crate::Result<Vec<Network>> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = core::ptr::null_mut();
        // SAFETY: a valid handle and interface, an out-pointer to a local.
        check(unsafe {
            WlanGetAvailableNetworkList(self.handle, &self.iface, 0, None, &mut list)
        })?;
        let _mem = WlanMem(list.cast());
        // SAFETY: as in `open`: the count gives the entries after the header, valid until freed.
        let raw: &[WLAN_AVAILABLE_NETWORK] = unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let items = core::ptr::addr_of!((*list).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            core::slice::from_raw_parts(items, n)
        };
        let mut out: Vec<Network> = Vec::new();
        for n in raw {
            let len = (n.dot11Ssid.uSSIDLength as usize).min(32);
            if len == 0 {
                continue; // hidden network: nothing to show
            }
            let ssid = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..len]).into_owned();
            let net = Network {
                ssid,
                signal: n.wlanSignalQuality.min(100),
                security: Security::from_auth(
                    n.dot11DefaultAuthAlgorithm,
                    n.bSecurityEnabled.as_bool(),
                ),
                connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                profile: (n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0)
                    .then(|| utf16_until_nul(&n.strProfileName))
                    .filter(|p| !p.is_empty()),
                access_points: n.uNumberOfBssids,
            };
            merge(&mut out, net);
        }
        sort(&mut out);
        Ok(out)
    }

    /// Asks the adapter to look for networks; the list is fresh about four seconds later.
    pub fn scan(&self) -> crate::Result<()> {
        // SAFETY: a valid handle and interface; no SSID or IE data.
        check(unsafe { WlanScan(self.handle, &self.iface, None, None, None) })
    }

    /// Connects with a saved profile. Returns once the request is accepted; the connection
    /// completes (or fails) a moment later.
    pub fn connect(&self, profile: &str) -> crate::Result<()> {
        let name = crate::wide(profile);
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(name.as_ptr()),
            pDot11Ssid: core::ptr::null_mut(),
            pDesiredBssidList: core::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        // SAFETY: `params` points at `name`, which outlives the call.
        check(unsafe { WlanConnect(self.handle, &self.iface, &params, None) })
    }

    /// Saves a profile for a network this PC has not joined, then connects with it.
    /// `password` is used only for the Personal kinds.
    pub fn connect_new(&self, net: &Network, password: &str) -> crate::Result<()> {
        let xml = profile_xml(&net.ssid, net.security, password).map_err(invalid)?;
        self.add_profile(&xml)?;
        self.connect(&net.ssid)
    }

    /// Saves a profile for a network that does not show its name, then connects with it.
    pub fn connect_hidden(
        &self,
        ssid: &str,
        security: Security,
        password: &str,
    ) -> crate::Result<()> {
        let xml = hidden_profile_xml(ssid, security, password).map_err(invalid)?;
        self.add_profile(&xml)?;
        self.connect(ssid)
    }

    /// The names of the saved profiles, those Windows tries first in front.
    pub fn profiles(&self) -> crate::Result<Vec<String>> {
        let mut list: *mut WLAN_PROFILE_INFO_LIST = core::ptr::null_mut();
        // SAFETY: a valid handle and interface, an out-pointer to a local.
        check(unsafe { WlanGetProfileList(self.handle, &self.iface, None, &mut list) })?;
        let _mem = WlanMem(list.cast());
        // SAFETY: as in `open`: the count gives the entries after the header, valid until freed.
        let raw: &[WLAN_PROFILE_INFO] = unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let items = core::ptr::addr_of!((*list).ProfileInfo).cast::<WLAN_PROFILE_INFO>();
            core::slice::from_raw_parts(items, n)
        };
        Ok(raw
            .iter()
            .map(|p| utf16_until_nul(&p.strProfileName))
            .filter(|p| !p.is_empty())
            .collect())
    }

    fn add_profile(&self, xml: &str) -> crate::Result<()> {
        let wxml = crate::wide(xml);
        let mut reason = 0u32;
        // SAFETY: valid handle and interface, NUL-terminated XML; flags 0 saves an all-users
        // profile (what Windows' own flyout does); `reason` is an out-pointer to a local.
        let r = unsafe {
            WlanSetProfile(
                self.handle,
                &self.iface,
                0,
                PCWSTR(wxml.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &mut reason,
            )
        };
        if r != 0 {
            // WlanReasonCodeToString's binding takes its output buffer as a shared slice, so
            // the code is shown as a number rather than written through a shared reference.
            return Err(crate::Error::new(
                WIN32_ERROR(r).to_hresult(),
                format!("Windows refused the network settings (reason {reason})"),
            ));
        }
        Ok(())
    }

    pub fn disconnect(&self) -> crate::Result<()> {
        // SAFETY: a valid handle and interface.
        check(unsafe { WlanDisconnect(self.handle, &self.iface, None) })
    }

    /// Deletes a saved profile: Windows forgets the network and its password.
    pub fn forget(&self, profile: &str) -> crate::Result<()> {
        let name = crate::wide(profile);
        // SAFETY: a valid handle and interface and a NUL-terminated name.
        check(unsafe { WlanDeleteProfile(self.handle, &self.iface, PCWSTR(name.as_ptr()), None) })
    }
}

/// Adds `net` to `out`, folding entries for the same name and security together: the
/// connected entry and a saved profile win, the signal is the best one.
fn merge(out: &mut Vec<Network>, net: Network) {
    match out
        .iter_mut()
        .find(|o| o.ssid == net.ssid && o.security == net.security)
    {
        Some(o) => {
            o.signal = o.signal.max(net.signal);
            o.access_points = o.access_points.max(net.access_points);
            if net.connected {
                o.connected = true;
                o.profile = net.profile.or(o.profile.take());
            } else if o.profile.is_none() {
                o.profile = net.profile;
            }
        }
        None => out.push(net),
    }
}

fn sort(v: &mut [Network]) {
    v.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.profile.is_some().cmp(&a.profile.is_some()))
            .then(b.signal.cmp(&a.signal))
            .then(a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
}

fn invalid(m: String) -> crate::Error {
    crate::Error::new(windows::core::HRESULT(0x8007_0057_u32 as i32), m) // E_INVALIDARG
}

/// As [`profile_xml`], for a network that does not show its name.
pub fn hidden_profile_xml(
    ssid: &str,
    security: Security,
    password: &str,
) -> Result<String, String> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("A network's name has 1 to 32 characters".into());
    }
    let xml = profile_xml(ssid, security, password)?;
    let end = "</SSIDConfig>";
    Ok(xml.replacen(end, &format!("<nonBroadcast>true</nonBroadcast>{end}"), 1))
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// The WLAN profile XML for joining `ssid`, or why it can't be made (a password that WPA
/// rejects, a kind this module does not set up).
pub fn profile_xml(ssid: &str, security: Security, password: &str) -> Result<String, String> {
    let (auth, enc) = match security {
        Security::Open => ("open", "none"),
        Security::EnhancedOpen => ("OWE", "AES"),
        Security::WpaPersonal => ("WPAPSK", "AES"),
        Security::Wpa2Personal => ("WPA2PSK", "AES"),
        Security::Wpa3Personal => ("WPA3SAE", "AES"),
        Security::Enterprise | Security::Other => {
            return Err("This network is joined through Windows' own sign-in".into());
        }
    };
    let key = if security.needs_password() {
        let n = password.chars().count();
        let hex64 = n == 64 && password.chars().all(|c| c.is_ascii_hexdigit());
        if !(8..=63).contains(&n) && !hex64 {
            return Err("The password needs 8 to 63 characters".into());
        }
        let kind = if hex64 { "networkKey" } else { "passPhrase" };
        format!(
            "<sharedKey><keyType>{kind}</keyType><protected>false</protected>\
             <keyMaterial>{}</keyMaterial></sharedKey>",
            xml_escape(password)
        )
    } else {
        String::new()
    };
    let hex: String = ssid.bytes().map(|b| format!("{b:02X}")).collect();
    let name = xml_escape(ssid);
    Ok(format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security><authEncryption><authentication>{auth}</authentication>\
         <encryption>{enc}</encryption><useOneX>false</useOneX></authEncryption>{key}\
         </security></MSM></WLANProfile>"
    ))
}

fn wifi_radio() -> crate::Result<Option<Radio>> {
    let radios = Radio::GetRadiosAsync()?.join()?;
    for i in 0..radios.Size()? {
        let r = radios.GetAt(i)?;
        if r.Kind()? == RadioKind::WiFi {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// Whether the Wi-Fi radio is on; `None` when there is no Wi-Fi radio. Blocking (WinRT).
pub fn radio_on() -> crate::Result<Option<bool>> {
    Ok(match wifi_radio()? {
        Some(r) => Some(r.State()? == RadioState::On),
        None => None,
    })
}

/// Turns Wi-Fi on or off. Fails when Windows denies it (radio access off in Privacy settings,
/// a hardware switch, airplane mode policy). Blocking (WinRT).
pub fn set_radio(on: bool) -> crate::Result<()> {
    let r = wifi_radio()?.ok_or_else(crate::Error::empty)?;
    let _ = Radio::RequestAccessAsync()?.join();
    let state = if on { RadioState::On } else { RadioState::Off };
    match r.SetStateAsync(state)?.join()? {
        RadioAccessStatus::Allowed => Ok(()),
        _ => Err(windows::core::Error::new(
            windows::core::HRESULT(0x8007_0005_u32 as i32), // E_ACCESSDENIED
            "Windows didn't allow changing Wi-Fi",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(ssid: &str, signal: u32, connected: bool, profile: Option<&str>) -> Network {
        Network {
            ssid: ssid.into(),
            signal,
            security: Security::Wpa2Personal,
            connected,
            profile: profile.map(Into::into),
            access_points: 1,
        }
    }

    #[test]
    fn entries_for_one_network_fold_together() {
        let mut v = Vec::new();
        merge(&mut v, net("Home", 40, false, None));
        merge(&mut v, net("Home", 70, true, Some("Home")));
        merge(&mut v, net("Cafe", 90, false, None));
        sort(&mut v);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].ssid, "Home");
        assert!(v[0].connected);
        assert_eq!(v[0].signal, 70);
        assert_eq!(v[0].profile.as_deref(), Some("Home"));
    }

    #[test]
    fn profile_xml_escapes_and_checks_the_password() {
        let x = profile_xml("A&B", Security::Wpa2Personal, "p<ss>word").unwrap();
        assert!(x.contains("<name>A&amp;B</name>"));
        assert!(x.contains("<hex>412642</hex>"));
        assert!(x.contains("<keyMaterial>p&lt;ss&gt;word</keyMaterial>"));
        assert!(x.contains("WPA2PSK"));
        assert!(profile_xml("A", Security::Wpa2Personal, "short").is_err());
        let open = profile_xml("Free", Security::Open, "").unwrap();
        assert!(open.contains("<authentication>open</authentication>"));
        assert!(!open.contains("sharedKey"));
        assert!(profile_xml("Corp", Security::Enterprise, "").is_err());
    }

    #[test]
    #[ignore = "reads this PC's Wi-Fi"]
    fn lists_networks() {
        match Wifi::open() {
            Ok(Some(w)) => {
                println!("radio on: {:?}", radio_on().map_err(|e| e.message()));
                let n = match w.networks() {
                    Ok(n) => n,
                    Err(e) => {
                        println!("{}: no list: {}", w.adapter, e.message());
                        return;
                    }
                };
                println!("{}: {} networks", w.adapter, n.len());
                for x in n.iter().take(8) {
                    println!(
                        "  {} {}% {} connected={} profile={:?}",
                        x.ssid,
                        x.signal,
                        x.security.label(),
                        x.connected,
                        x.profile
                    );
                }
            }
            other => println!("no Wi-Fi: {:?}", other.err()),
        }
    }
}
