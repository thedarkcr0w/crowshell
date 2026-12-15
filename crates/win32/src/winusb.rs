//! The USB screens that are connected ([`find`]: by the configuration manager, never by
//! opening them) and the link to one ([`Opened`]): through Windows' own WinUSB driver, the
//! two bulk pipes of its first interface, nothing else ([`Screen`]); or, for 0416:5302, its
//! HID collection ([`crate::usbscreen::hid::HidScreen`], found as the child of the USB
//! device: [`hid_path`]). What goes over them is [`crate::usbscreen`]'s, and only what that
//! checked.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/using-winusb-api-to-communicate-with-a-usb-device>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_initialize>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_queryinterfacesettings>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_querypipe>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_writepipe>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_readpipe>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_setpipepolicy>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/winusb-functions-for-pipe-policy-modification>
//!   (`PIPE_TRANSFER_TIMEOUT`; `SHORT_PACKET_TERMINATE`, for 87AD:70DB's pictures only)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_getoverlappedresult>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_free>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_device_interface_listw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_open_devnode_key>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/automatic-installation-of-winusb>
//!   (`DeviceInterfaceGUIDs`, which the device's own descriptors give WinUSB)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_parent>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_device_interface_propertyw>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_gethidguid>
//!
//! Blocking: worker threads only.

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent,
    CM_LOCATE_DEVNODE_NORMAL, CM_Open_DevNode_Key, CM_REGISTRY_HARDWARE, CR_SUCCESS,
    RegDisposition_OpenExisting,
};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows::Win32::Devices::Properties::{DEVPKEY_Device_InstanceId, DEVPROPTYPE};
use windows::Win32::Devices::Usb::{
    PIPE_TRANSFER_TIMEOUT, SHORT_PACKET_TERMINATE, USB_INTERFACE_DESCRIPTOR, UsbdPipeTypeBulk,
    WINUSB_INTERFACE_HANDLE, WINUSB_PIPE_INFORMATION, WinUsb_Free, WinUsb_GetOverlappedResult,
    WinUsb_Initialize, WinUsb_QueryInterfaceSettings, WinUsb_QueryPipe, WinUsb_ReadPipe,
    WinUsb_SetPipePolicy, WinUsb_WritePipe,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::OVERLAPPED;
use windows::Win32::System::Registry::{
    HKEY, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegQueryValueExW,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::{GUID, PCWSTR};

use crate::usbscreen::hid::HidScreen;
use crate::usbscreen::{Checked, Link, PRODUCT_LY, PRODUCT_LY1, VENDOR, Wire};

/// `GUID_DEVINTERFACE_USB_DEVICE`
/// <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/guid-devinterface-usb-device>
const USB_DEVICE: GUID = GUID::from_u128(0xA5DCBF10_6530_11D2_901F_00C04FB951ED);

/// One of Thermalright's USB screens: its ids, its name, the protocol CrowShell speaks to it
/// (`None`: not supported), and why not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    pub vendor: u16,
    pub product: u16,
    pub name: &'static str,
    pub wire: Option<Wire>,
    pub why: &'static str,
}

const fn kind(vendor: u16, product: u16, name: &'static str, wire: Option<Wire>) -> Kind {
    Kind {
        vendor,
        product,
        name,
        wire,
        why: "",
    }
}

/// Speaks SCSI through Windows' storage driver (TRCC's `USBLCD.exe`, InfoPanel's
/// `ScsiPanelDevice`): it would be opened as a disk, which takes an administrator, and sent
/// vendor commands by a disk number; a wrong number sends them to a real disk.
const SCSI: &str = "it speaks SCSI as a disk; that needs an administrator, and a mistake \
                    would send its commands to a real disk";

/// Thermalright's screens that are known (thermalright-trcc-linux `core/registry.py`,
/// InfoPanel `ThermalrightPanelModelDatabase.SupportedDevices`), and what CrowShell does with
/// them. The Frozen Vision 360 speaks over ADB (Android's debugging bridge): left out.
pub const KNOWN: [Kind; 7] = [
    kind(
        VENDOR,
        PRODUCT_LY,
        "Thermalright Trofeo Vision",
        Some(Wire::Ly),
    ),
    kind(
        VENDOR,
        PRODUCT_LY1,
        "Thermalright Trofeo Vision (LY1)",
        Some(Wire::Ly1),
    ),
    kind(0x0416, 0x5302, "Thermalright screen (HID)", Some(Wire::Hid)),
    kind(0x0416, 0x5406, "Thermalright screen (ALi)", Some(Wire::Ali)),
    kind(0x87AD, 0x70DB, "Thermalright screen", Some(Wire::Bulk)),
    Kind {
        why: SCSI,
        ..kind(0x0402, 0x3922, "Thermalright screen (SCSI)", None)
    },
    Kind {
        why: SCSI,
        ..kind(0x87CD, 0x70DB, "Thermalright screen (SCSI)", None)
    },
];

/// A screen that is connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub vendor: u16,
    pub product: u16,
    /// Its serial number, or what Windows calls it when it has none: tells screens apart
    /// across restarts.
    pub serial: String,
    /// `USB\VID_0416&PID_5408\…`.
    pub instance: String,
    /// The interface of `GUID_DEVINTERFACE_USB_DEVICE`.
    pub path: String,
    pub name: &'static str,
    pub kind: Kind,
}

impl Found {
    /// Whether CrowShell speaks to it.
    pub fn supported(&self) -> bool {
        self.kind.wire.is_some()
    }

    /// The protocol it speaks, where CrowShell speaks it.
    pub fn wire(&self) -> Option<Wire> {
        self.kind.wire
    }

    /// Whether no screen of its ids was ever tried by CrowShell (only the LY bar was).
    pub fn untested(&self) -> bool {
        self.kind.wire != Some(Wire::Ly)
    }

    /// "0416:5408".
    pub fn ids(&self) -> String {
        format!("{:04X}:{:04X}", self.vendor, self.product)
    }
}

/// What a device interface path says (pure): ids, serial and instance id, from
/// `\\?\USB#VID_0416&PID_5408#202551DDCA23#{a5dcbf10-…}`.
pub fn read_path(path: &str) -> Option<Found> {
    let (vendor, product) = crate::hid::ids_in(path)?;
    let kind = *KNOWN
        .iter()
        .find(|k| (k.vendor, k.product) == (vendor, product))?;
    let body = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut parts = body.split('#');
    let (bus, ids, serial) = (parts.next()?, parts.next()?, parts.next()?);
    if !bus.eq_ignore_ascii_case("usb") || serial.is_empty() {
        return None;
    }
    Some(Found {
        vendor,
        product,
        serial: serial.to_string(),
        instance: format!("USB\\{ids}\\{serial}").to_uppercase(),
        path: path.to_string(),
        name: kind.name,
        kind,
    })
}

/// The interfaces of a class, of one device or of all.
fn interfaces(class: &GUID, device: Option<&str>) -> Vec<String> {
    let id = device.map(crate::wide);
    let id = id.as_ref().map_or(PCWSTR::null(), |w| PCWSTR(w.as_ptr()));
    // The list can grow between the two calls; a few tries are enough.
    for _ in 0..3 {
        let mut len = 0u32;
        // SAFETY: a local out-pointer; the id is NUL-terminated and outlives the call.
        let r = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                class,
                id,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if r != CR_SUCCESS || len <= 1 {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: the buffer's length is passed by the binding; the id as above.
        let r = unsafe {
            CM_Get_Device_Interface_ListW(class, id, &mut buf, CM_GET_DEVICE_INTERFACE_LIST_PRESENT)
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

/// The screens of [`KNOWN`] that are connected now. Nothing is opened.
pub fn find() -> Vec<Found> {
    let mut all: Vec<Found> = interfaces(&USB_DEVICE, None)
        .iter()
        .filter_map(|p| read_path(p))
        .collect();
    all.sort_by_key(|f| (!f.supported(), f.serial.clone()));
    all.dedup_by(|a, b| a.instance == b.instance);
    all
}

/// The interface classes WinUSB was given for a device (`DeviceInterfaceGUIDs`), from the
/// device's key in the registry.
fn winusb_classes(instance: &str) -> Vec<GUID> {
    let Ok(node) = crate::devices::locate(instance, CM_LOCATE_DEVNODE_NORMAL) else {
        return Vec::new();
    };
    let mut key = HKEY::default();
    // SAFETY: a local out-pointer; the key is closed below.
    let r = unsafe {
        CM_Open_DevNode_Key(
            node,
            KEY_READ.0,
            0,
            RegDisposition_OpenExisting,
            &mut key,
            CM_REGISTRY_HARDWARE,
        )
    };
    if r != CR_SUCCESS {
        return Vec::new();
    }
    let mut found = Vec::new();
    for name in ["DeviceInterfaceGUIDs", "DeviceInterfaceGUID"] {
        let w = crate::wide(name);
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        let mut kind = REG_VALUE_TYPE::default();
        // SAFETY: an open key, a NUL-terminated name, a buffer of the length passed.
        let r = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(w.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if r.is_ok() {
            buf.truncate(bytes as usize / 2);
            found.extend(guids_in(&String::from_utf16_lossy(&buf)));
        }
    }
    // SAFETY: the key opened above, closed once.
    let _ = unsafe { RegCloseKey(key) };
    found
}

/// The GUIDs in a registry value of one or several (pure): `{…}\0{…}\0`.
pub fn guids_in(text: &str) -> Vec<GUID> {
    text.split('\0')
        .map(|s| s.trim().trim_start_matches('{').trim_end_matches('}'))
        .filter_map(|s| GUID::try_from(s).ok())
        .collect()
}

/// The instance id of the device an interface belongs to.
fn instance_of(path: &str) -> Option<String> {
    let w = crate::wide(path);
    let mut buf = [0u16; 512];
    let mut len = size_of_val(&buf) as u32;
    let mut kind = DEVPROPTYPE::default();
    // SAFETY: NUL-terminated path; the buffer holds `len` bytes.
    let r = unsafe {
        CM_Get_Device_Interface_PropertyW(
            PCWSTR(w.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            0,
        )
    };
    if r != CR_SUCCESS {
        return None;
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Whether a device is `instance` or lies below it, a few levels down (a composite device's
/// interface, then its HID collection).
fn below(id: &str, instance: &str) -> bool {
    let Ok(mut node) = crate::devices::locate(id, CM_LOCATE_DEVNODE_NORMAL) else {
        return false;
    };
    for _ in 0..3 {
        let mut up = 0u32;
        // SAFETY: a plain call with a local out-pointer.
        if unsafe { CM_Get_Parent(&mut up, node, 0) } != CR_SUCCESS {
            return false;
        }
        node = up;
        let id = crate::devices::node_property(node, &DEVPKEY_Device_InstanceId)
            .and_then(|b| crate::devices::strings(&b).into_iter().next());
        if id.is_some_and(|id| id.eq_ignore_ascii_case(instance)) {
            return true;
        }
    }
    false
}

/// The HID collection of a screen that is found: of its ids, below its USB device. Nothing is
/// opened.
pub fn hid_path(found: &Found) -> Option<String> {
    // SAFETY: no arguments.
    let class = unsafe { HidD_GetHidGuid() };
    crate::hid::interfaces(&class)
        .into_iter()
        .filter(|p| crate::hid::ids_in(p) == Some((found.vendor, found.product)))
        .find(|p| instance_of(p).is_some_and(|id| below(&id, &found.instance)))
}

/// A screen that is open, by its protocol's way.
pub enum Opened {
    Usb(Screen),
    Hid(HidScreen),
}

impl Opened {
    /// Opens a screen CrowShell speaks to. Never in a test of this crate.
    pub fn open(found: &Found) -> crate::Result<Self> {
        match found.wire() {
            Some(Wire::Hid) => {
                if cfg!(test) {
                    return Err(refused("this USB device is not opened"));
                }
                let path =
                    hid_path(found).ok_or_else(|| refused("its HID collection is not there"))?;
                HidScreen::open(&path).map(Opened::Hid)
            }
            _ => Screen::open(found).map(Opened::Usb),
        }
    }
}

impl Link for Opened {
    fn put(&mut self, what: Checked<'_>) -> crate::Result<()> {
        match self {
            Opened::Usb(s) => s.put(what),
            Opened::Hid(s) => s.put(what),
        }
    }

    fn get(&mut self, into: &mut [u8], ms: u32) -> crate::Result<usize> {
        match self {
            Opened::Usb(s) => s.get(into, ms),
            Opened::Hid(s) => s.get(into, ms),
        }
    }

    fn exchange(&mut self, what: Checked<'_>, into: &mut [u8], ms: u32) -> crate::Result<usize> {
        match self {
            Opened::Usb(s) => s.exchange(what, into, ms),
            Opened::Hid(s) => s.exchange(what, into, ms),
        }
    }
}

/// An error that says why a screen is not opened.
pub fn refused(why: &str) -> crate::Error {
    crate::Error::new(windows::Win32::Foundation::E_ACCESSDENIED, why)
}

/// The screen's two bulk pipes (of interface 0 in configuration 1, which WinUSB chose).
pub struct Screen {
    wire: Wire,
    file: HANDLE,
    usb: WINUSB_INTERFACE_HANDLE,
    out: u8,
    into: u8,
    /// The timeouts the pipes have now, in milliseconds: out and in.
    waits: (u32, u32),
    /// Writes that fill their last packet end with an empty one (87AD:70DB's pictures).
    terminated: bool,
}

/// How long a write of the handshake, and of a picture, may take (InfoPanel's), the latter
/// longer for a large one (thermalright-trcc-linux: a quarter of a millisecond a byte on top).
const HELLO_WRITE_MS: u32 = 5000;
const WRITE_MS: u32 = 1000;

fn write_ms(len: usize) -> u32 {
    WRITE_MS.max((len / 4 + 100).min(30_000) as u32)
}

impl Screen {
    /// Opens a screen CrowShell speaks to. Never in a test of this crate.
    pub fn open(found: &Found) -> crate::Result<Self> {
        let wire = match found.wire() {
            Some(w @ (Wire::Ly | Wire::Ly1 | Wire::Ali | Wire::Bulk)) => w,
            _ => return Err(refused("this USB device is not opened")),
        };
        if cfg!(test) {
            return Err(refused("this USB device is not opened"));
        }
        // The interface WinUSB was given, else the device's own (which WinUSB answers on too
        // when it is the device's driver).
        let paths = winusb_classes(&found.instance)
            .into_iter()
            .flat_map(|g| interfaces(&g, Some(&found.instance)))
            .chain([found.path.clone()]);
        let mut last = crate::Error::empty();
        for p in paths {
            match Self::open_path(&p, wire) {
                Ok(s) => return Ok(s),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn open_path(path: &str, wire: Wire) -> crate::Result<Self> {
        let w = crate::wide(path);
        // SAFETY: a NUL-terminated path; the handle is ours (closed by drop).
        let file = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }?;
        let mut s = Self {
            wire,
            file,
            usb: WINUSB_INTERFACE_HANDLE::default(),
            out: 0,
            into: 0,
            waits: (0, 0),
            terminated: false,
        };
        // SAFETY: a live file handle and a local out-pointer; freed by drop.
        unsafe { WinUsb_Initialize(file, &mut s.usb) }?;
        let mut d = USB_INTERFACE_DESCRIPTOR::default();
        // SAFETY: a live interface handle and a local out-pointer.
        unsafe { WinUsb_QueryInterfaceSettings(s.usb, 0, &mut d) }?;
        for i in 0..d.bNumEndpoints {
            let mut p = WINUSB_PIPE_INFORMATION::default();
            // SAFETY: as above; `i` is below the number of endpoints.
            unsafe { WinUsb_QueryPipe(s.usb, 0, i, &mut p) }?;
            if p.PipeType != UsbdPipeTypeBulk {
                continue;
            }
            match p.PipeId & 0x80 {
                0 if s.out == 0 => s.out = p.PipeId,
                0x80 if s.into == 0 => s.into = p.PipeId,
                _ => {}
            }
        }
        if s.out == 0 || s.into == 0 {
            let why = "the device has no pair of bulk pipes";
            return Err(crate::Error::new(windows::Win32::Foundation::E_FAIL, why));
        }
        Ok(s)
    }

    /// Gives the pipes these timeouts, where they have others.
    fn wait(&mut self, out: Option<u32>, into: Option<u32>) -> crate::Result<()> {
        if let Some(ms) = out.filter(|ms| *ms != self.waits.0) {
            self.set_timeout(self.out, ms)?;
            self.waits.0 = ms;
        }
        if let Some(ms) = into.filter(|ms| *ms != self.waits.1) {
            self.set_timeout(self.into, ms)?;
            self.waits.1 = ms;
        }
        Ok(())
    }

    fn write(&mut self, what: Checked<'_>) -> crate::Result<()> {
        if what.wire() != self.wire {
            return Err(refused("a packet of another protocol"));
        }
        let b = what.bytes();
        let ms = if what.is_hello() {
            HELLO_WRITE_MS
        } else {
            write_ms(b.len())
        };
        // USBLCDNEW and InfoPanel end a picture of 87AD:70DB that fills its last packet with
        // an empty one; the handshake goes without.
        if self.wire == Wire::Bulk && !what.is_hello() && !self.terminated {
            self.terminate()?;
        }
        self.wait(Some(ms), None)?;
        let mut sent = 0u32;
        // SAFETY: a live interface handle; the buffer and count outlive the call, which
        // returns when it is done (no OVERLAPPED).
        unsafe { WinUsb_WritePipe(self.usb, self.out, b, Some(&mut sent), None) }?;
        if sent as usize != b.len() {
            let why = format!("{sent} of {} bytes were taken", b.len());
            return Err(crate::Error::new(windows::Win32::Foundation::E_FAIL, why));
        }
        Ok(())
    }

    /// `SHORT_PACKET_TERMINATE` on the out pipe: a UCHAR, TRUE.
    fn terminate(&mut self) -> crate::Result<()> {
        let on = 1u8;
        // SAFETY: a live interface handle; the value is a UCHAR that outlives the call.
        unsafe {
            WinUsb_SetPipePolicy(
                self.usb,
                self.out,
                SHORT_PACKET_TERMINATE,
                size_of::<u8>() as u32,
                (&raw const on).cast(),
            )
        }?;
        self.terminated = true;
        Ok(())
    }

    fn set_timeout(&self, pipe: u8, ms: u32) -> crate::Result<()> {
        // SAFETY: a live interface handle; the value is a ULONG that outlives the call.
        unsafe {
            WinUsb_SetPipePolicy(
                self.usb,
                pipe,
                PIPE_TRANSFER_TIMEOUT,
                size_of::<u32>() as u32,
                (&raw const ms).cast(),
            )
        }
    }

    /// The pipes: out and in.
    pub fn pipes(&self) -> (u8, u8) {
        (self.out, self.into)
    }

    /// The protocol it was opened for.
    pub fn wire(&self) -> Wire {
        self.wire
    }
}

impl Link for Screen {
    fn put(&mut self, what: Checked<'_>) -> crate::Result<()> {
        self.write(what)
    }

    fn get(&mut self, into: &mut [u8], ms: u32) -> crate::Result<usize> {
        self.wait(None, Some(ms))?;
        let mut got = 0u32;
        // SAFETY: as in `write`, with a buffer of the length the binding passes.
        let r = unsafe { WinUsb_ReadPipe(self.usb, self.into, Some(into), Some(&mut got), None) };
        match r {
            Ok(()) => Ok(got as usize),
            Err(e) if e.code() == ERROR_SEM_TIMEOUT.to_hresult() => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// The read is posted first and waited for after the write (TRCC's and InfoPanel's
    /// handshake): it ends when the answer is there, or with the pipe's timeout.
    fn exchange(&mut self, what: Checked<'_>, into: &mut [u8], ms: u32) -> crate::Result<usize> {
        self.wait(None, Some(ms))?;
        // SAFETY: a manual-reset event of our own, closed below.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
        let ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        // SAFETY: a live interface handle; `into` and `ov` stay in place until the read has
        // ended, which `WinUsb_GetOverlappedResult` below waits for whatever the write did.
        let posted = unsafe { WinUsb_ReadPipe(self.usb, self.into, Some(into), None, Some(&ov)) };
        let pending = match &posted {
            Ok(()) => true,
            Err(e) => e.code() == ERROR_IO_PENDING.to_hresult(),
        };
        let wrote = self.write(what);
        let mut got = 0u32;
        let read = if pending {
            // SAFETY: the read posted above, with its OVERLAPPED; waits for it to end.
            unsafe { WinUsb_GetOverlappedResult(self.usb, &ov, &mut got, true) }
        } else {
            posted
        };
        // SAFETY: our event, no longer used by the read that ended.
        let _ = unsafe { CloseHandle(event) };
        wrote?;
        match read {
            Ok(()) => Ok(got as usize),
            // No answer is no failure: the caller goes on without one.
            Err(_) => Ok(0),
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if !self.usb.0.is_null() {
            // SAFETY: the interface handle of `open_path`, freed once.
            let _ = unsafe { WinUsb_Free(self.usb) };
        }
        // SAFETY: the file handle of `open_path`, closed once.
        let _ = unsafe { CloseHandle(self.file) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_read() {
        let p = r"\\?\USB#VID_0416&PID_5408#202551DDCA23#{a5dcbf10-6530-11d2-901f-00c04fb951ed}";
        let f = read_path(p).unwrap();
        assert_eq!((f.vendor, f.product), (0x0416, 0x5408));
        assert_eq!(f.serial, "202551DDCA23");
        assert_eq!(f.instance, r"USB\VID_0416&PID_5408\202551DDCA23");
        assert!(f.supported());
        assert_eq!(f.ids(), "0416:5408");
        assert!(!f.untested());
        let one = read_path(&p.replace("5408", "5409")).unwrap();
        assert_eq!((one.wire(), one.untested()), (Some(Wire::Ly1), true));
        let scsi = read_path(&p.replace("VID_0416&PID_5408", "VID_0402&PID_3922")).unwrap();
        assert!(!scsi.supported() && !scsi.kind.why.is_empty());
        // Not one of Thermalright's screens, though of the same vendor; and odd paths.
        assert!(read_path(&p.replace("5408", "1234")).is_none());
        assert!(read_path(r"\\?\HID#VID_0416&PID_5408#1#{x}").is_none());
        assert!(read_path(r"\\?\USB#VID_0416&PID_5408").is_none());
    }

    #[test]
    fn guids_of_a_value() {
        let g = guids_in("{dee824ef-729b-4a0e-9c14-b7117d33a817}\0{bad}\0\0");
        assert_eq!(g, [GUID::from_u128(0xdee824ef_729b_4a0e_9c14_b7117d33a817)]);
        assert!(guids_in("").is_empty());
    }

    #[test]
    fn nothing_is_opened_in_a_test() {
        let p = r"\\?\USB#VID_0416&PID_5408#X#{a5dcbf10-6530-11d2-901f-00c04fb951ed}";
        assert!(Screen::open(&read_path(p).unwrap()).is_err());
        assert!(Opened::open(&read_path(p).unwrap()).is_err());
        let hid = read_path(&p.replace("5408", "5302")).unwrap();
        assert_eq!(hid.wire(), Some(Wire::Hid));
        assert!(Screen::open(&hid).is_err() && Opened::open(&hid).is_err());
    }

    #[test]
    fn finding_opens_nothing() {
        // Only the configuration manager is asked.
        for f in find() {
            assert!(!f.serial.is_empty());
        }
    }
}
