//! Saved Wi-Fi networks: how Windows joins them (by itself or not, metered, under a made-up
//! hardware address, in which order) and their passwords; and where the networks in range
//! are on the air. More of [`Wifi`]; blocks as it does.
//!
//! - WlanGetProfile: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlangetprofile>
//! - WlanSetProfilePosition: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlansetprofileposition>
//! - WlanGetNetworkBssList: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlangetnetworkbsslist>
//! - WlanQueryInterface: <https://learn.microsoft.com/en-us/windows/win32/api/wlanapi/nf-wlanapi-wlanqueryinterface>
//! - WcmQueryProperty: <https://learn.microsoft.com/en-us/windows/win32/api/wcmapi/nf-wcmapi-wcmqueryproperty>
//! - WcmSetProperty: <https://learn.microsoft.com/en-us/windows/win32/api/wcmapi/nf-wcmapi-wcmsetproperty>
//! - MacRandomization: <https://learn.microsoft.com/en-us/windows/win32/nativewifi/wlan-profileschema-macrandomization-wlanprofile-element>

use windows::Win32::NetworkManagement::WiFi::{
    DOT11_PHY_TYPE, WLAN_BSS_ENTRY, WLAN_BSS_LIST, WLAN_CONNECTION_ATTRIBUTES,
    WLAN_PROFILE_GET_PLAINTEXT_KEY, WLAN_PROFILE_USER, WlanGetNetworkBssList, WlanGetProfile,
    WlanQueryInterface, WlanSetProfile, WlanSetProfilePosition, dot11_BSS_type_any,
    dot11_phy_type_eht, dot11_phy_type_he, dot11_phy_type_ht, dot11_phy_type_vht,
    wlan_intf_opcode_current_connection,
};
use windows::Win32::NetworkManagement::WindowsConnectionManager::{
    WCM_CONNECTION_COST_DATA, WCM_CONNECTION_COST_FIXED, WCM_CONNECTION_COST_SOURCE_USER,
    WCM_CONNECTION_COST_UNKNOWN, WCM_CONNECTION_COST_UNRESTRICTED, WcmFreeMemory, WcmQueryProperty,
    WcmSetProperty, wcm_intf_property_connection_cost,
};
use windows::core::{PCWSTR, PWSTR};

use super::{Wifi, WlanMem, check};

/// The hardware address this PC shows to a network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Address {
    /// Its own, the same everywhere.
    #[default]
    Real,
    /// One made up for this network.
    Random,
    /// Another one every day.
    Daily,
}

/// How a saved network is joined.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Saved {
    /// Joined without being asked when it is in range.
    pub auto: bool,
    pub address: Address,
    /// Programs hold back on it; `None`: Windows doesn't say.
    pub metered: Option<bool>,
    /// It has a password.
    pub password: bool,
}

/// Where an access point is on the air.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Air {
    pub ssid: String,
    /// "AA:BB:CC:DD:EE:FF".
    pub point: String,
    /// Decibels: -30 is near, -90 hardly there.
    pub dbm: i32,
    /// "2.4 GHz", "5 GHz", "6 GHz".
    pub band: &'static str,
    pub channel: u32,
    /// "Wi-Fi 6".
    pub kind: &'static str,
}

/// The connection that is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub point: String,
    /// Megabits per second.
    pub receive: u32,
    pub send: u32,
    pub kind: &'static str,
}

fn kind(p: DOT11_PHY_TYPE) -> &'static str {
    match p {
        p if p == dot11_phy_type_ht => "Wi-Fi 4",
        p if p == dot11_phy_type_vht => "Wi-Fi 5",
        p if p == dot11_phy_type_he => "Wi-Fi 6",
        p if p == dot11_phy_type_eht => "Wi-Fi 7",
        _ => "an older Wi-Fi",
    }
}

/// Band and channel of a frequency in megahertz.
fn place(mhz: u32) -> (&'static str, u32) {
    match mhz {
        2484 => ("2.4 GHz", 14),
        2400..2484 => ("2.4 GHz", mhz.saturating_sub(2407) / 5),
        5955..=7125 => ("6 GHz", (mhz - 5950) / 5),
        5000..5955 => ("5 GHz", (mhz - 5000) / 5),
        _ => ("", 0),
    }
}

fn point(mac: &[u8; 6]) -> String {
    let v: Vec<String> = mac.iter().map(|b| format!("{b:02X}")).collect();
    v.join(":")
}

// --- The profile's text -----------------------------------------------------------------------

const RANDOM: &str = "http://www.microsoft.com/networking/WLAN/profile/v3";

/// What is between the first `<tag ...>` and `</tag>`.
fn inside<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let from = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let to = from + xml[from..].find(&format!("</{tag}>"))?;
    Some(xml[from..to].trim())
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn read(xml: &str) -> Saved {
    let yes = |tag| inside(xml, tag).is_some_and(|v| v == "true" || v == "1");
    Saved {
        // Networks are joined by themselves unless told otherwise.
        auto: inside(xml, "connectionMode") != Some("manual"),
        address: match (yes("enableRandomization"), yes("randomizeEveryday")) {
            (true, true) => Address::Daily,
            (true, false) => Address::Random,
            _ => Address::Real,
        },
        metered: None,
        password: inside(xml, "keyMaterial").is_some(),
    }
}

fn with_auto(xml: &str, auto: bool) -> Option<String> {
    let to = if auto { "auto" } else { "manual" };
    if let Some(now) = inside(xml, "connectionMode") {
        let was = format!("<connectionMode>{now}</connectionMode>");
        let is = format!("<connectionMode>{to}</connectionMode>");
        return Some(xml.replacen(&was, &is, 1)).filter(|x| x.contains(&is));
    }
    let after = "</connectionType>";
    let is = format!("{after}<connectionMode>{to}</connectionMode>");
    Some(xml.replacen(after, &is, 1)).filter(|x| x.contains(&is))
}

fn with_address(xml: &str, to: Address) -> Option<String> {
    let mut xml = xml.to_string();
    // Another seed is another made-up address: the one there was is kept.
    let seed = inside(&xml, "randomizationSeed").map(str::to_string);
    if let Some(from) = xml.find("<MacRandomization") {
        let end = "</MacRandomization>";
        let to = from + xml[from..].find(end)? + end.len();
        xml.replace_range(from..to, "");
    }
    let at = xml.rfind("</WLANProfile>")?;
    let seed = match seed {
        Some(s) => format!("<randomizationSeed>{s}</randomizationSeed>"),
        None => String::new(),
    };
    let daily = match to {
        Address::Daily => "<randomizeEveryday>true</randomizeEveryday>",
        _ => "",
    };
    let part = format!(
        "<MacRandomization xmlns=\"{RANDOM}\"><enableRandomization>{}</enableRandomization>\
         {daily}{seed}</MacRandomization>",
        to != Address::Real
    );
    xml.insert_str(at, &part);
    Some(xml)
}

fn odd() -> crate::Error {
    super::invalid("This network's settings can't be changed here".into())
}

impl Wifi {
    /// A saved network's settings as Windows writes them, and the flags that go with them.
    fn xml(&self, name: &str, plain: bool) -> crate::Result<(String, u32)> {
        let w = crate::wide(name);
        let mut p = PWSTR::null();
        let mut flags = if plain {
            WLAN_PROFILE_GET_PLAINTEXT_KEY
        } else {
            0
        };
        // SAFETY: a valid handle and interface, a NUL-terminated name, out-pointers to
        // locals; the text is freed once, after it was read.
        unsafe {
            check(WlanGetProfile(
                self.handle,
                &self.iface,
                PCWSTR(w.as_ptr()),
                None,
                &mut p,
                Some(&mut flags),
                None,
            ))?;
            let _mem = WlanMem(p.0.cast());
            Ok((p.to_string().unwrap_or_default(), flags))
        }
    }

    /// Writes a saved network's settings back; a password that is not shown stays what it is.
    fn put(&self, xml: &str, flags: u32) -> crate::Result<()> {
        let w = crate::wide(xml);
        let mut reason = 0u32;
        // SAFETY: as in `add_profile`.
        check(unsafe {
            WlanSetProfile(
                self.handle,
                &self.iface,
                flags & WLAN_PROFILE_USER,
                PCWSTR(w.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &mut reason,
            )
        })
    }

    /// How a saved network is joined.
    pub fn saved(&self, name: &str) -> crate::Result<Saved> {
        let (xml, _) = self.xml(name, false)?;
        let mut s = read(&xml);
        s.metered = self.metered(name);
        Ok(s)
    }

    /// A saved network's password; `None` when only an administrator may see it.
    pub fn password(&self, name: &str) -> crate::Result<Option<String>> {
        let (xml, _) = self.xml(name, true)?;
        Ok(
            match (inside(&xml, "protected"), inside(&xml, "keyMaterial")) {
                (Some("true"), _) => None,
                (_, Some(k)) => Some(unescape(k)),
                (_, None) => Some(String::new()),
            },
        )
    }

    pub fn set_auto(&self, name: &str, auto: bool) -> crate::Result<()> {
        let (xml, flags) = self.xml(name, false)?;
        self.put(&with_auto(&xml, auto).ok_or_else(odd)?, flags)
    }

    /// Holds from the next time the network is joined.
    pub fn set_address(&self, name: &str, to: Address) -> crate::Result<()> {
        let (xml, flags) = self.xml(name, false)?;
        self.put(&with_address(&xml, to).ok_or_else(odd)?, flags)
    }

    /// Puts a saved network at this place (0: the first) among those Windows tries.
    pub fn set_place(&self, name: &str, place: u32) -> crate::Result<()> {
        let w = crate::wide(name);
        // SAFETY: a valid handle and interface, a NUL-terminated name.
        check(unsafe {
            WlanSetProfilePosition(self.handle, &self.iface, PCWSTR(w.as_ptr()), place, None)
        })
    }

    fn metered(&self, name: &str) -> Option<bool> {
        let w = crate::wide(name);
        let (mut size, mut p) = (0u32, core::ptr::null_mut());
        // SAFETY: a NUL-terminated name, out-pointers to locals; the data is read where it is
        // as long as what is read, and freed once.
        unsafe {
            let r = WcmQueryProperty(
                Some(&self.iface),
                PCWSTR(w.as_ptr()),
                wcm_intf_property_connection_cost,
                None,
                &mut size,
                &mut p,
            );
            if r != 0 || p.is_null() {
                return None;
            }
            let cost = (size as usize >= size_of::<WCM_CONNECTION_COST_DATA>()).then(|| {
                p.cast::<WCM_CONNECTION_COST_DATA>()
                    .read_unaligned()
                    .ConnectionCost
            });
            WcmFreeMemory(p.cast());
            match cost? {
                c if c == WCM_CONNECTION_COST_UNKNOWN.0 as u32 => None,
                c => Some(c & WCM_CONNECTION_COST_UNRESTRICTED.0 as u32 == 0),
            }
        }
    }

    pub fn set_metered(&self, name: &str, yes: bool) -> crate::Result<()> {
        let w = crate::wide(name);
        let cost = match yes {
            true => WCM_CONNECTION_COST_FIXED,
            false => WCM_CONNECTION_COST_UNRESTRICTED,
        };
        let mut data = Vec::new();
        data.extend((cost.0 as u32).to_ne_bytes());
        data.extend(WCM_CONNECTION_COST_SOURCE_USER.0.to_ne_bytes());
        debug_assert_eq!(data.len(), size_of::<WCM_CONNECTION_COST_DATA>());
        // SAFETY: a NUL-terminated name; the binding passes the data's length.
        check(unsafe {
            WcmSetProperty(
                Some(&self.iface),
                PCWSTR(w.as_ptr()),
                wcm_intf_property_connection_cost,
                None,
                Some(&data),
            )
        })
    }

    /// The access points in range, the nearest first.
    pub fn air(&self) -> crate::Result<Vec<Air>> {
        let mut list: *mut WLAN_BSS_LIST = core::ptr::null_mut();
        // SAFETY: a valid handle and interface; every network, so no name; an out-pointer to
        // a local.
        check(unsafe {
            WlanGetNetworkBssList(
                self.handle,
                &self.iface,
                None,
                dot11_BSS_type_any,
                false,
                None,
                &mut list,
            )
        })?;
        let _mem = WlanMem(list.cast());
        // SAFETY: the count gives the entries after the header, valid until freed.
        let raw: &[WLAN_BSS_ENTRY] = unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let items = core::ptr::addr_of!((*list).wlanBssEntries).cast::<WLAN_BSS_ENTRY>();
            core::slice::from_raw_parts(items, n)
        };
        let mut v: Vec<Air> = raw
            .iter()
            .map(|b| {
                let len = (b.dot11Ssid.uSSIDLength as usize).min(32);
                let (band, channel) = place(b.ulChCenterFrequency / 1000);
                Air {
                    ssid: String::from_utf8_lossy(&b.dot11Ssid.ucSSID[..len]).into_owned(),
                    point: point(&b.dot11Bssid),
                    dbm: b.lRssi,
                    band,
                    channel,
                    kind: kind(b.dot11BssPhyType),
                }
            })
            .collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.dbm));
        Ok(v)
    }

    /// The connection that is up.
    pub fn link(&self) -> Option<Link> {
        let (mut size, mut p) = (0u32, core::ptr::null_mut());
        // SAFETY: a valid handle and interface, out-pointers to locals; the data is of the
        // structure asked for where it is as long as that, and freed by `_mem`.
        unsafe {
            let r = WlanQueryInterface(
                self.handle,
                &self.iface,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut p,
                None,
            );
            let _mem = WlanMem(p);
            if r != 0 || (size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                return None;
            }
            let a = (*p.cast::<WLAN_CONNECTION_ATTRIBUTES>()).wlanAssociationAttributes;
            Some(Link {
                point: point(&a.dot11Bssid),
                receive: a.ulRxRate / 1000,
                send: a.ulTxRate / 1000,
                kind: kind(a.dot11PhyType),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Security, profile_xml};
    use super::*;

    #[test]
    fn channels() {
        assert_eq!(place(2412), ("2.4 GHz", 1));
        assert_eq!(place(2472), ("2.4 GHz", 13));
        assert_eq!(place(2484), ("2.4 GHz", 14));
        assert_eq!(place(5180), ("5 GHz", 36));
        assert_eq!(place(5885), ("5 GHz", 177));
        assert_eq!(place(5955), ("6 GHz", 1));
        assert_eq!(place(0), ("", 0));
    }

    #[test]
    fn settings_are_changed_one_at_a_time() {
        let xml = profile_xml("A&B", Security::Wpa2Personal, "p<ss>word").unwrap();
        let s = read(&xml);
        assert!(s.auto && s.password && s.address == Address::Real);
        let manual = with_auto(&xml, false).unwrap();
        assert!(!read(&manual).auto);
        assert_eq!(with_auto(&manual, true).unwrap(), xml);
        let daily = with_address(&xml, Address::Daily).unwrap();
        assert_eq!(read(&daily).address, Address::Daily);
        assert!(daily.ends_with("</MacRandomization></WLANProfile>"));
        let one = with_address(&daily, Address::Random).unwrap();
        assert_eq!(read(&one).address, Address::Random);
        let real = with_address(&one, Address::Real).unwrap();
        assert_eq!(read(&real).address, Address::Real);
        assert_eq!(real.matches("<MacRandomization").count(), 1);
        assert_eq!(unescape(inside(&real, "keyMaterial").unwrap()), "p<ss>word");
        // What Windows gives back.
        let seeded = one.replace(
            "</MacRandomization>",
            "<randomizationSeed>77</randomizationSeed></MacRandomization>",
        );
        let again = with_address(&seeded, Address::Daily).unwrap();
        assert!(again.contains(
            "<randomizeEveryday>true</randomizeEveryday><randomizationSeed>77</randomizationSeed>"
        ));
        assert!(with_address("nonsense", Address::Real).is_none());
        assert!(with_auto("nonsense", true).is_none());
    }
}
