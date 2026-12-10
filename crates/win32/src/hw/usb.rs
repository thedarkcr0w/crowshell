//! USB devices and the speed each one really runs at, hub by hub, as Microsoft's USBView
//! sample asks.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/usbioctl/ni-usbioctl-ioctl_usb_get_node_connection_information_ex>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/usbioctl/ni-usbioctl-ioctl_usb_get_node_connection_information_ex_v2>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/usbioctl/ni-usbioctl-ioctl_usb_get_node_connection_driverkey_name>

use windows::core::GUID;

use super::dev::{Device, GENERIC_WRITE, interfaces, names_by_driver_key};
use super::{le_u16, le_u32};

const GUID_DEVINTERFACE_USB_HUB: GUID = GUID::from_u128(0xf18a0e88_c30c_11d0_8815_00a0c906bed8);
// CTL_CODE(FILE_DEVICE_USB, 258 / 264 / 274 / 279, METHOD_BUFFERED, FILE_ANY_ACCESS)
const GET_NODE_INFORMATION: u32 = 0x0022_0408;
const GET_DRIVERKEY_NAME: u32 = 0x0022_0420;
const GET_CONNECTION_EX: u32 = 0x0022_0448;
const GET_CONNECTION_EX_V2: u32 = 0x0022_045C;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbDevice {
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    pub hub: bool,
    /// "USB 2.0, 480 Mbps".
    pub speed: &'static str,
    /// It could run faster in another port.
    pub could_be_faster: bool,
}

fn speed_text(speed: u8, v2: u32) -> &'static str {
    // EX_V2 flags: 1 at SuperSpeed or better, 4 at SuperSpeedPlus or better.
    if v2 & 4 != 0 {
        "USB 3.2, 10 Gbps or more"
    } else if v2 & 1 != 0 {
        "USB 3.0, 5 Gbps"
    } else {
        match speed {
            0 => "USB 1.1, 1.5 Mbps",
            1 => "USB 1.1, 12 Mbps",
            2 => "USB 2.0, 480 Mbps",
            _ => "USB 3.0, 5 Gbps",
        }
    }
}

/// Reads one connected port from its `USB_NODE_CONNECTION_INFORMATION_EX` bytes: vendor,
/// product, hub, speed; `None` when nothing is connected.
fn port(b: &[u8]) -> Option<(u16, u16, bool, u8)> {
    (le_u32(b, 31)? == 1).then_some((
        le_u16(b, 12)?,
        le_u16(b, 14)?,
        *b.get(24)? != 0,
        *b.get(23)?,
    ))
}

/// Everything plugged in, the devices first, then the hubs.
pub fn list() -> Vec<UsbDevice> {
    let names = names_by_driver_key();
    let mut out = Vec::new();
    for path in interfaces(&GUID_DEVINTERFACE_USB_HUB) {
        let Ok(hub) = Device::open(&path, GENERIC_WRITE) else {
            continue;
        };
        // USB_NODE_INFORMATION: the node type, then the hub descriptor (length, type, ports).
        let mut node = [0u8; 76];
        if hub.ask(GET_NODE_INFORMATION, &[], &mut node).is_err() {
            continue;
        }
        for i in 1..=node[6] as u32 {
            let mut q = [0u8; 400];
            q[..4].copy_from_slice(&i.to_le_bytes());
            let mut b = q;
            if hub.ask(GET_CONNECTION_EX, &q, &mut b).is_err() {
                continue;
            }
            let Some((vendor, product, is_hub, speed)) = port(&b) else {
                continue;
            };
            // Index, length, the protocols asked about (all three), flags.
            let mut v2 = [0u8; 16];
            for (k, v) in [i, 16, 7, 0].iter().enumerate() {
                v2[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            let q2 = v2;
            let flags = match hub.ask(GET_CONNECTION_EX_V2, &q2, &mut v2) {
                Ok(_) => le_u32(&v2, 12).unwrap_or(0),
                Err(_) => 0,
            };
            let mut key = [0u8; 1024];
            key[..4].copy_from_slice(&i.to_le_bytes());
            let q3 = key;
            let name = hub
                .ask(GET_DRIVERKEY_NAME, &q3, &mut key)
                .ok()
                .map(|_| {
                    let units: Vec<u16> = key[8..]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .take_while(|&c| c != 0)
                        .collect();
                    String::from_utf16_lossy(&units).to_lowercase()
                })
                .and_then(|k| names.iter().find(|(d, _)| *d == k))
                .map(|(_, n)| n.clone());
            out.push(UsbDevice {
                name: name.unwrap_or_else(|| format!("USB device {vendor:04X}:{product:04X}")),
                vendor,
                product,
                hub: is_hub,
                speed: speed_text(speed, flags),
                // Capable of SuperSpeed (2) without running at it (1), or Plus (8 and 4).
                could_be_faster: (flags & 2 != 0 && flags & 1 == 0)
                    || (flags & 8 != 0 && flags & 4 == 0),
            });
        }
    }
    out.sort_by_key(|d| (d.hub, d.name.to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_port() {
        let mut b = [0u8; 40];
        assert_eq!(port(&b), None, "nothing connected");
        b[31] = 1;
        b[12..14].copy_from_slice(&0x046Du16.to_le_bytes());
        b[23] = 1;
        assert_eq!(port(&b), Some((0x046D, 0, false, 1)));
        assert_eq!(speed_text(3, 7), "USB 3.2, 10 Gbps or more");
        assert_eq!(speed_text(2, 2), "USB 2.0, 480 Mbps");
    }

    #[test]
    fn lists_this_pcs_devices() {
        for d in list() {
            eprintln!("{d:?}");
        }
    }
}
