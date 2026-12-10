//! Which HID and USB devices are connected, read only: vendor and product ids, names, usage
//! pages. Opening asks for no access, so nothing is taken from the program that uses a device.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_device_interface_listw>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_getpreparseddata>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/nf-hidpi-hidp_getcaps>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_getproductstring>

use core::ffi::c_void;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes,
    HidD_GetHidGuid, HidD_GetManufacturerString, HidD_GetPreparsedData, HidD_GetProductString,
    HidP_GetCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::core::{GUID, PCWSTR};

/// `GUID_DEVINTERFACE_USB_DEVICE`
/// <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/guid-devinterface-usb-device>
const USB_DEVICE: GUID = GUID::from_u128(0xA5DCBF10_6530_11D2_901F_00C04FB951ED);

/// One top-level collection of a HID device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    /// The device interface path, which opens it. Windows keeps it across restarts as long as
    /// the device stays in its port.
    pub path: String,
    pub vendor: u16,
    pub product: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub maker: String,
    pub name: String,
}

/// An open device; closed when dropped.
pub(crate) struct Handle(HANDLE);

// SAFETY: a file handle may be used from any thread.
unsafe impl Send for Handle {}

impl Handle {
    /// Opens a device without asking to read or write its input and output reports; feature
    /// reports need no more than this (`IOCTL_HID_GET_FEATURE` is `FILE_ANY_ACCESS`).
    pub(crate) fn open(path: &str) -> crate::Result<Self> {
        let p = crate::wide(path);
        // SAFETY: NUL-terminated path; the handle is ours (closed by drop).
        let h = unsafe {
            CreateFileW(
                PCWSTR(p.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }?;
        Ok(Self(h))
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }

    /// Calls `f` with the parsed report descriptor.
    pub(crate) fn preparsed<R>(&self, f: impl FnOnce(PHIDP_PREPARSED_DATA) -> R) -> Option<R> {
        let mut data = PHIDP_PREPARSED_DATA::default();
        // SAFETY: a live handle and a local out-pointer; the data is freed below.
        if unsafe { HidD_GetPreparsedData(self.0, &mut data) } == 0 {
            return None;
        }
        let r = f(data);
        // SAFETY: data from HidD_GetPreparsedData, freed once.
        unsafe { HidD_FreePreparsedData(data) };
        Some(r)
    }

    fn text(&self, read: unsafe fn(HANDLE, *mut c_void, u32) -> u8) -> String {
        // "The maximum string length is 126 characters."
        let mut buf = [0u16; 128];
        let bytes = size_of_val(&buf) as u32;
        // SAFETY: a live handle; the buffer holds `bytes` bytes.
        if unsafe { read(self.0, buf.as_mut_ptr().cast(), bytes) } == 0 {
            return String::new();
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n]).trim().to_string()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: closes our handle once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Paths of the connected devices with an interface.
pub(crate) fn interfaces(class: &GUID) -> Vec<String> {
    // The list can grow between the two calls; a few tries are enough.
    for _ in 0..3 {
        let mut len = 0u32;
        // SAFETY: a local out-pointer; no device id (all devices).
        let r = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                class,
                PCWSTR::null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if r != CR_SUCCESS || len == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: the buffer's length is passed by the binding.
        let r = unsafe {
            CM_Get_Device_Interface_ListW(
                class,
                PCWSTR::null(),
                &mut buf,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if r == CR_SUCCESS {
            return buf
                .split(|&c| c == 0)
                .filter(|s| !s.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
        }
    }
    Vec::new()
}

/// The HID devices connected now.
pub fn devices() -> Vec<Device> {
    // SAFETY: no arguments.
    let class = unsafe { HidD_GetHidGuid() };
    interfaces(&class).into_iter().filter_map(read).collect()
}

fn read(path: String) -> Option<Device> {
    let h = Handle::open(&path).ok()?;
    let mut a = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    // SAFETY: a live handle; `a` has its size set.
    if unsafe { HidD_GetAttributes(h.raw(), &mut a) } == 0 {
        return None;
    }
    let caps = h.preparsed(|p| {
        let mut caps = HIDP_CAPS::default();
        // SAFETY: live preparsed data and a local out-pointer.
        (unsafe { HidP_GetCaps(p, &mut caps) } == HIDP_STATUS_SUCCESS).then_some(caps)
    })??;
    Some(Device {
        vendor: a.VendorID,
        product: a.ProductID,
        usage_page: caps.UsagePage,
        usage: caps.Usage,
        maker: h.text(HidD_GetManufacturerString),
        name: h.text(HidD_GetProductString),
        path,
    })
}

/// Vendor and product ids of the USB devices connected now, HID or not.
pub fn usb_ids() -> Vec<(u16, u16)> {
    interfaces(&USB_DEVICE)
        .iter()
        .filter_map(|p| ids_in(p))
        .collect()
}

/// The ids in a device path such as `\\?\usb#vid_1220&pid_8fe0#...` (pure; unit tested).
pub fn ids_in(path: &str) -> Option<(u16, u16)> {
    let p = path.to_ascii_lowercase();
    let after = |key: &str| {
        let at = p.find(key)? + key.len();
        u16::from_str_radix(p.get(at..at + 4)?, 16).ok()
    };
    Some((after("vid_")?, after("pid_")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_from_paths() {
        assert_eq!(
            ids_in(r"\\?\USB#VID_1220&PID_8FE0#8&1fb63bb6&0&12#{a5dcbf10}"),
            Some((0x1220, 0x8FE0))
        );
        assert_eq!(ids_in(r"\\?\usb#root_hub30#5"), None);
        assert_eq!(ids_in(r"\\?\usb#vid_12&pid"), None);
    }

    #[test]
    fn lists_without_trouble() {
        for d in devices() {
            assert!(!d.path.is_empty());
        }
    }
}
