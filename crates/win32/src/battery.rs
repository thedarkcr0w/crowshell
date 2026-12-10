//! How full the batteries of devices are, as far as Windows or the device itself says it in a
//! standard way: Bluetooth devices, and HID devices with the usage "Battery Strength".
//! Worker threads only.
//!
//! What Windows read from a Bluetooth device (the hands-free profile of a headset, or the
//! Battery Service of a Low Energy device) is a property of its device node, the one that
//! Windows' own Settings shows. Its number is in no header; whether the device is connected,
//! without which the property is old, comes from [`crate::bluetooth`].
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_propertyw>
//! - HID Usage Tables 1.4, page 0x06, usage 0x20:
//!   <https://www.usb.org/sites/default/files/hut1_4.pdf>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/nf-hidpi-hidp_getusagevalue>

use windows::Win32::Devices::DeviceAndDriverInstallation::CM_LOCATE_DEVNODE_NORMAL;
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidP_Feature, HidP_GetCaps,
    HidP_GetUsageValue, HidP_GetValueCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_ClassGuid, DEVPKEY_Device_ContainerId, DEVPKEY_Device_FriendlyName, DEVPKEY_NAME,
};
use windows::Win32::Foundation::DEVPROPKEY;
use windows::core::GUID;

use crate::devices::{self, guid, locate, node_property};
use crate::hid;
use crate::hidio::Channel;

/// Percent, as a byte.
const BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
    pid: 2,
};

// Device setup classes.
// <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/system-defined-device-setup-classes-available-to-vendors>
const MOUSE: GUID = GUID::from_u128(0x4D36E96F_E325_11CE_BFC1_08002BE10318);
const KEYBOARD: GUID = GUID::from_u128(0x4D36E96B_E325_11CE_BFC1_08002BE10318);
const MEDIA: GUID = GUID::from_u128(0x4D36E96C_E325_11CE_BFC1_08002BE10318);
const ENDPOINT: GUID = GUID::from_u128(0xC166523C_FE0C_4A94_A586_F1A80CFBBF3E);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Mouse,
    Keyboard,
    Headset,
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    pub name: String,
    pub kind: Kind,
    pub percent: u8,
}

struct Node {
    id: String,
    node: u32,
    container: Option<GUID>,
}

impl Node {
    fn of(id: String) -> Option<Self> {
        let node = locate(&id, CM_LOCATE_DEVNODE_NORMAL).ok()?;
        let container = node_property(node, &DEVPKEY_Device_ContainerId).and_then(|b| guid(&b));
        Some(Self {
            id,
            node,
            container,
        })
    }

    fn name(&self) -> Option<String> {
        [&DEVPKEY_Device_FriendlyName, &DEVPKEY_NAME]
            .into_iter()
            .find_map(|k| {
                let b = node_property(self.node, k)?;
                devices::strings(&b).into_iter().next()
            })
    }

    /// The node of the Bluetooth device itself, not of a service it has.
    fn is_device(&self) -> bool {
        let id = self.id.to_ascii_uppercase();
        id.starts_with(r"BTHENUM\DEV_") || id.starts_with(r"BTHLE\DEV_")
    }
}

/// The Bluetooth devices that are connected and say how full they are.
pub fn bluetooth() -> Vec<Found> {
    let ids = devices::present_ids().unwrap_or_default();
    let of_bluetooth = |id: &&String| id.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("BTH"));
    let nodes: Vec<Node> = ids
        .iter()
        .filter(of_bluetooth)
        .filter_map(|id| Node::of(id.clone()))
        .collect();
    let mut found: Vec<(Option<GUID>, Found)> = Vec::new();
    for n in &nodes {
        let Some(percent) = node_property(n.node, &BLUETOOTH_BATTERY)
            .and_then(|b| b.first().copied())
            .filter(|p| *p <= 100)
        else {
            continue;
        };
        if found.iter().any(|f| f.0.is_some() && f.0 == n.container) {
            continue;
        }
        let device = nodes
            .iter()
            .find(|d| d.is_device() && d.container.is_some() && d.container == n.container);
        if let Some(name) = device.unwrap_or(n).name() {
            let kind = Kind::Other;
            found.push((
                n.container,
                Found {
                    name,
                    kind,
                    percent,
                },
            ));
        }
    }
    if found.is_empty() {
        return Vec::new(); // the rest takes longer
    }
    let connected = crate::bluetooth::paired().unwrap_or_default();
    found.retain(|(_, f)| {
        let paired = connected.iter().find(|d| d.name == f.name);
        paired.is_none_or(|d| d.connected != Some(false))
    });
    // What else the device is to Windows tells what kind it is.
    if found.iter().any(|f| f.0.is_some()) {
        let all: Vec<Node> = ids.into_iter().filter_map(Node::of).collect();
        for (container, f) in found.iter_mut().filter(|f| f.0.is_some()) {
            let classes: Vec<GUID> = all
                .iter()
                .filter(|n| n.container == *container)
                .filter_map(|n| guid(&node_property(n.node, &DEVPKEY_Device_ClassGuid)?))
                .collect();
            f.kind = kind_of(&classes);
        }
    }
    found.into_iter().map(|f| f.1).collect()
}

/// What a device with parts of these classes is (pure; unit tested). A keyboard with a wheel
/// has a mouse in it, and a headset has keys.
fn kind_of(classes: &[GUID]) -> Kind {
    let has = |c: GUID| classes.contains(&c);
    match () {
        _ if has(ENDPOINT) || has(MEDIA) => Kind::Headset,
        _ if has(KEYBOARD) => Kind::Keyboard,
        _ if has(MOUSE) => Kind::Mouse,
        _ => Kind::Other,
    }
}

/// "Battery Strength" of a HID device, in percent; `None` for one that has no such thing.
pub fn strength(d: &hid::Device) -> Option<u8> {
    const PAGE: u16 = 0x06;
    const STRENGTH: u16 = 0x20;
    let h = hid::Handle::open(&d.path).ok()?;
    h.preparsed(|data| {
        let v = feature_values(data)
            .into_iter()
            .find(|v| v.UsagePage == PAGE && v.IsRange == 0 && usage(v) == STRENGTH)?;
        let channel = Channel::open(&d.path).ok()?;
        let report = channel.get_feature(v.ReportID, channel.sizes().2).ok()?;
        let mut is = 0u32;
        // SAFETY: live preparsed data, a local out-pointer, and the report of this device.
        let r = unsafe {
            HidP_GetUsageValue(
                HidP_Feature,
                PAGE,
                Some(v.LinkCollection),
                STRENGTH,
                &mut is,
                data,
                &report,
            )
        };
        (r == HIDP_STATUS_SUCCESS)
            .then(|| percent(is as i32, v.LogicalMin, v.LogicalMax))
            .flatten()
    })
    .flatten()
}

fn usage(v: &HIDP_VALUE_CAPS) -> u16 {
    // SAFETY: both layouts are plain integers; the caller has seen that this one is filled.
    unsafe { v.Anonymous.NotRange.Usage }
}

/// Where a value is between the least and the most it can be (pure; unit tested).
fn percent(is: i32, least: i32, most: i32) -> Option<u8> {
    if most <= least || !(least..=most).contains(&is) {
        return None;
    }
    Some((i64::from(is - least) * 100 / i64::from(most - least)) as u8)
}

fn feature_values(data: PHIDP_PREPARSED_DATA) -> Vec<HIDP_VALUE_CAPS> {
    let mut caps = HIDP_CAPS::default();
    // SAFETY: live preparsed data and a local out-pointer.
    if unsafe { HidP_GetCaps(data, &mut caps) } != HIDP_STATUS_SUCCESS {
        return Vec::new();
    }
    let mut n = caps.NumberFeatureValueCaps;
    if n == 0 {
        return Vec::new();
    }
    let mut v = vec![HIDP_VALUE_CAPS::default(); n as usize];
    // SAFETY: `v` holds `n` elements; live preparsed data.
    if unsafe { HidP_GetValueCaps(HidP_Feature, v.as_mut_ptr(), &mut n, data) }
        != HIDP_STATUS_SUCCESS
    {
        return Vec::new();
    }
    v.truncate(n as usize);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strengths() {
        assert_eq!(percent(50, 0, 100), Some(50));
        assert_eq!(percent(255, 0, 255), Some(100));
        assert_eq!(percent(7, 0, 5), None);
        assert_eq!(percent(0, 0, 0), None);
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of(&[KEYBOARD, MOUSE]), Kind::Keyboard);
        assert_eq!(kind_of(&[KEYBOARD, ENDPOINT]), Kind::Headset);
        assert_eq!(kind_of(&[]), Kind::Other);
    }

    #[test]
    fn reads_without_trouble() {
        for f in bluetooth() {
            assert!(f.percent <= 100);
        }
    }
}
