//! Opening devices and asking them questions (`DeviceIoControl`), and listing device
//! interfaces (SetupAPI). Read-only codes only.

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SETUP_DI_REGISTRY_PROPERTY,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SPDRP_DEVICEDESC,
    SPDRP_DRIVER, SPDRP_FRIENDLYNAME, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{GUID, PCWSTR};

pub const GENERIC_READ: u32 = 0x8000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;

/// An open device, closed on drop.
pub struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Device {
    /// Opens `path` with `access` (0 asks only for questions any user may put).
    pub fn open(path: &str, access: u32) -> crate::Result<Self> {
        let p = crate::wide(path);
        // SAFETY: NUL-terminated path; the handle is owned by the returned value.
        unsafe {
            CreateFileW(
                PCWSTR(p.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map(Self)
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }

    /// Sends a control code; the answer's length in `out`.
    pub fn ask(&self, code: u32, input: &[u8], out: &mut [u8]) -> crate::Result<usize> {
        let mut got = 0u32;
        // SAFETY: both buffers and their lengths are passed together and outlive the call,
        // which is synchronous (the device was opened without FILE_FLAG_OVERLAPPED).
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                (!input.is_empty()).then(|| input.as_ptr().cast()),
                input.len() as u32,
                (!out.is_empty()).then(|| out.as_mut_ptr().cast()),
                out.len() as u32,
                Some(&mut got),
                None,
            )?;
        }
        Ok(got as usize)
    }
}

struct DeviceList(HDEVINFO);

impl Drop for DeviceList {
    fn drop(&mut self) {
        // SAFETY: a list made by SetupDiGetClassDevsW, released once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Device paths of every present device with this interface.
pub fn interfaces(class: &GUID) -> Vec<String> {
    // SAFETY: `class` outlives the call; the list is released on drop.
    let Ok(list) = (unsafe {
        SetupDiGetClassDevsW(
            Some(class),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return Vec::new();
    };
    let list = DeviceList(list);
    let mut out = Vec::new();
    for i in 0.. {
        let mut d = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: a live list; `d` has its size set; enumeration ends with an error.
        if unsafe { SetupDiEnumDeviceInterfaces(list.0, None, class, i, &mut d) }.is_err() {
            break;
        }
        // 8-byte aligned storage for the detail record: its size field, then the path.
        let mut buf = vec![0u64; 300];
        buf[0] = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u64;
        // SAFETY: `buf` is the size passed and starts with the record's own size.
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                list.0,
                &d,
                Some(buf.as_mut_ptr().cast()),
                (buf.len() * 8) as u32,
                None,
                None,
            )
        };
        if ok.is_ok() {
            let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_le_bytes()).collect();
            let units: Vec<u16> = bytes[4..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&c| c != 0)
                .collect();
            out.push(String::from_utf16_lossy(&units));
        }
    }
    out
}

/// (driver key, name) of every present device: the key is how USB ports name theirs.
pub fn names_by_driver_key() -> Vec<(String, String)> {
    // SAFETY: no class (all of them); released on drop.
    let Ok(list) = (unsafe {
        SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
    }) else {
        return Vec::new();
    };
    let list = DeviceList(list);
    let mut out = Vec::new();
    for i in 0.. {
        let mut d = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: a live list; `d` has its size set; enumeration ends with an error.
        if unsafe { SetupDiEnumDeviceInfo(list.0, i, &mut d) }.is_err() {
            break;
        }
        let text = |p: SETUP_DI_REGISTRY_PROPERTY| -> Option<String> {
            let mut buf = vec![0u8; 1024];
            // SAFETY: `buf` and its length are passed together; the property is a string.
            unsafe { SetupDiGetDeviceRegistryPropertyW(list.0, &d, p, None, Some(&mut buf), None) }
                .ok()?;
            let units: Vec<u16> = buf
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&c| c != 0)
                .collect();
            Some(String::from_utf16_lossy(&units)).filter(|s| !s.is_empty())
        };
        if let Some(key) = text(SPDRP_DRIVER)
            && let Some(name) = text(SPDRP_FRIENDLYNAME).or_else(|| text(SPDRP_DEVICEDESC))
        {
            out.push((key.to_lowercase(), name));
        }
    }
    out
}
