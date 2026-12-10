//! Drives that can be taken out of the PC (USB drives, memory cards, discs), and taking one
//! out safely: what Explorer's "Safely Remove Hardware" does. Drives may have to wake up for
//! this: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_request_device_ejectw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_get_device_number>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_eject_media>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_lock_volume>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/guid-devinterface-wpd>

use std::mem::size_of;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
    CM_Request_Device_EjectW, CR_SUCCESS, PNP_VETO_TYPE, PNP_VetoOutstandingOpen,
    PNP_VetoWindowsApp, PNP_VetoWindowsService,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_Capabilities, DEVPKEY_Device_InstanceId, DEVPKEY_NAME, DEVPROPTYPE,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BusTypeMmc, BusTypeSd, BusTypeUsb, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING, STORAGE_BUS_TYPE,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_CHECK_VERIFY2,
    IOCTL_STORAGE_EJECT_MEDIA, IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
    STORAGE_DEVICE_DESCRIPTOR, STORAGE_DEVICE_NUMBER, STORAGE_PROPERTY_QUERY,
    StorageDeviceProperty,
};
use windows::core::{GUID, PCWSTR};

use crate::devices;

const DISK: GUID = GUID::from_u128(0x53f56307_b6bf_11d0_94f2_00a0c91efb8b);
const WPD: GUID = GUID::from_u128(0x6AC27878_A6FA_4155_BA85_F98F491D4F33);

/// What kind of thing a drive is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Usb,
    Card,
    Disc,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Usb => "USB drive",
            Kind::Card => "Memory card",
            Kind::Disc => "Disc",
        }
    }
}

/// A drive that can be taken out, with something in it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Drive {
    pub letter: char,
    pub kind: Kind,
    /// Its volume's name; empty when it has none.
    pub label: String,
    /// The device container it is in ([`crate::containers`]).
    pub container: Option<String>,
}

impl Drive {
    /// "Holiday (F:)", "USB drive (F:)".
    pub fn title(&self) -> String {
        let name = match self.label.as_str() {
            "" => self.kind.name(),
            l => l,
        };
        format!("{name} ({}:)", self.letter)
    }

    pub fn root(&self) -> String {
        format!("{}:\\", self.letter)
    }
}

/// A phone, camera or player that shows its files without being a drive.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// What it is opened by ([`crate::mtp::Phone::open`]).
    pub path: String,
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned and open; closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open(path: &str, access: u32) -> crate::Result<Handle> {
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; the handle is ours.
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map(Handle)
}

fn control(h: &Handle, code: u32) -> crate::Result<()> {
    let mut n = 0u32;
    // SAFETY: a live handle; these codes take and give nothing.
    unsafe { DeviceIoControl(h.0, code, None, 0, None, 0, Some(&mut n), None) }
}

/// What kind of drive a letter is, when it can be taken out.
fn kind_of(letter: char) -> Option<Kind> {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    const CDROM: u32 = 5;
    let root = crate::wide(&format!("{letter}:\\"));
    // SAFETY: NUL-terminated root.
    let t = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    match t {
        CDROM => return Some(Kind::Disc),
        REMOVABLE | FIXED => {}
        _ => return None,
    }
    let h = open(&format!(r"\\.\{letter}:"), 0).ok()?;
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        ..Default::default()
    };
    let mut room = [0u64; 128];
    let mut n = 0u32;
    // SAFETY: both buffers have the sizes passed and outlive the synchronous call.
    unsafe {
        DeviceIoControl(
            h.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&q as *const STORAGE_PROPERTY_QUERY).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(room.as_mut_ptr().cast()),
            size_of_val(&room) as u32,
            Some(&mut n),
            None,
        )
    }
    .ok()?;
    if (n as usize) < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return None;
    }
    // SAFETY: the buffer is aligned and large enough, and was filled by the call above.
    let bus: STORAGE_BUS_TYPE =
        unsafe { (*room.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>()).BusType };
    match bus {
        b if b == BusTypeUsb => Some(Kind::Usb),
        b if b == BusTypeSd || b == BusTypeMmc => Some(Kind::Card),
        _ => None,
    }
}

/// The drives that can be taken out and are ready: a card reader without a card is not.
pub fn drives() -> Vec<Drive> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|i| mask & (1 << i) != 0);
    let found: Vec<(char, Kind)> = letters
        .map(|i| (b'A' + i) as char)
        .filter_map(|l| Some((l, kind_of(l)?)))
        .filter(|(l, _)| {
            open(&format!(r"\\.\{l}:"), 0)
                .and_then(|h| control(&h, IOCTL_STORAGE_CHECK_VERIFY2))
                .is_ok()
        })
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    let named = crate::files::drives();
    found
        .into_iter()
        .map(|(letter, kind)| {
            let root = format!("{letter}:\\");
            let label = named.iter().find(|d| d.root == root);
            Drive {
                letter,
                kind,
                label: label.map(|d| d.label.clone()).unwrap_or_default(),
                container: disk_of(letter).and_then(|id| crate::containers::of_device(&id)),
            }
        })
        .collect()
}

/// Phones, cameras and players that are plugged in.
pub fn phones() -> Vec<Phone> {
    let paths = crate::hid::interfaces(&WPD);
    let mut out: Vec<Phone> = Vec::new();
    for path in paths {
        // Drives are listed here too, through a device of Windows' own making.
        if path.to_ascii_lowercase().contains("wpdbusenum") {
            continue;
        }
        let Some(id) = instance_of(&path) else {
            continue;
        };
        let name = devices::raw_property(&id, &DEVPKEY_NAME);
        let name = name.and_then(|b| devices::strings(&b).into_iter().next());
        out.push(Phone {
            name: name.unwrap_or_else(|| "Phone".into()),
            id,
            path,
        });
    }
    out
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

/// Which device a volume or disk is (its kind and its number).
fn number_of(h: &Handle) -> Option<(u32, u32)> {
    let mut d = STORAGE_DEVICE_NUMBER::default();
    let mut n = 0u32;
    // SAFETY: a live handle; the structure is what this code fills, with its size.
    unsafe {
        DeviceIoControl(
            h.0,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&mut d as *mut STORAGE_DEVICE_NUMBER).cast()),
            size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            Some(&mut n),
            None,
        )
    }
    .ok()?;
    Some((d.DeviceType, d.DeviceNumber))
}

/// The instance id of the disk a drive letter lies on.
fn disk_of(letter: char) -> Option<String> {
    let want = number_of(&open(&format!(r"\\.\{letter}:"), 0).ok()?)?;
    crate::hid::interfaces(&DISK)
        .into_iter()
        .find(|p| open(p, 0).ok().and_then(|h| number_of(&h)) == Some(want))
        .and_then(|p| instance_of(&p))
}

/// Takes a drive out: writes what is not written yet and lets go of it. The words say why
/// not.
pub fn eject(letter: char) -> Result<(), String> {
    match kind_of(letter) {
        Some(Kind::Usb) => eject_usb(letter),
        Some(Kind::Disc) => open(&format!(r"\\.\{letter}:"), GENERIC_READ.0)
            .and_then(|h| control(&h, IOCTL_STORAGE_EJECT_MEDIA))
            .map_err(|e| e.message()),
        Some(Kind::Card) => eject_media(letter).map_err(|e| e.message()),
        None => Err("it is not a drive that can be taken out".into()),
    }
}

/// Lets go of a memory card, which stays in its reader until it is pulled out.
fn eject_media(letter: char) -> crate::Result<()> {
    let h = open(&format!(r"\\.\{letter}:"), GENERIC_READ.0 | GENERIC_WRITE.0)?;
    // Only when nobody has a file open on it: a few tries, for what is just being closed.
    let mut locked = Err(crate::Error::empty());
    for _ in 0..6 {
        locked = control(&h, FSCTL_LOCK_VOLUME);
        if locked.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    locked?;
    control(&h, FSCTL_DISMOUNT_VOLUME)?;
    // A reader that can't push it out is fine: it can be pulled.
    let _ = control(&h, IOCTL_STORAGE_EJECT_MEDIA);
    Ok(())
}

fn eject_usb(letter: char) -> Result<(), String> {
    let gone = || "Windows doesn't say which device it is".to_string();
    let disk = disk_of(letter).ok_or_else(gone)?;
    let mut node = devices::locate(&disk, CM_LOCATE_DEVNODE_NORMAL).map_err(|e| e.message())?;
    // The disk itself cannot be taken out: the thing with the plug can.
    for _ in 0..4 {
        let mut up = 0u32;
        // SAFETY: a plain call with a local out-pointer.
        if unsafe { CM_Get_Parent(&mut up, node, 0) } != CR_SUCCESS {
            return Err(gone());
        }
        node = up;
        if removable(node) {
            return request(node);
        }
    }
    Err(gone())
}

/// Windows says the device can be unplugged (`CM_DEVCAP_REMOVABLE`).
fn removable(node: u32) -> bool {
    const REMOVABLE: u32 = 4;
    devices::node_property(node, &DEVPKEY_Device_Capabilities)
        .and_then(|b| Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?)))
        .is_some_and(|c| c & REMOVABLE != 0)
}

fn request(node: u32) -> Result<(), String> {
    let mut why = PNP_VETO_TYPE::default();
    let mut name = [0u16; 260];
    for left in (0..3).rev() {
        name[0] = 0;
        // SAFETY: the buffers outlive the call; with one for the name, Windows shows nothing.
        let r = unsafe { CM_Request_Device_EjectW(node, Some(&mut why), Some(&mut name), 0) };
        if r == CR_SUCCESS {
            return Ok(());
        }
        if left > 0 {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    }
    let n = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    Err(veto_text(why, &String::from_utf16_lossy(&name[..n])))
}

/// Who does not let go of it (pure; unit tested).
fn veto_text(why: PNP_VETO_TYPE, name: &str) -> String {
    let program = why == PNP_VetoWindowsApp || why == PNP_VetoWindowsService;
    if program && !name.is_empty() {
        format!("{name} is using it")
    } else if program || why == PNP_VetoOutstandingOpen {
        "something on it is open: close it and try again".into()
    } else {
        "Windows doesn't let go of it now".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        let mut d = Drive {
            letter: 'F',
            kind: Kind::Usb,
            label: String::new(),
            container: None,
        };
        assert_eq!(d.title(), "USB drive (F:)");
        d.label = "Holiday".into();
        assert_eq!(
            (d.title(), d.root()),
            ("Holiday (F:)".into(), "F:\\".into())
        );
    }

    #[test]
    fn says_who_holds_it() {
        assert_eq!(veto_text(PNP_VetoWindowsApp, "Paint"), "Paint is using it");
        assert!(veto_text(PNP_VetoOutstandingOpen, "").contains("open"));
        assert!(veto_text(PNP_VETO_TYPE::default(), "X").contains("Windows"));
    }

    #[test]
    #[ignore = "reads this machine's drives"]
    fn lists_what_can_be_taken_out() {
        println!("{:?}\n{:?}", drives(), phones());
        for l in 'A'..='Z' {
            if let Some(id) = disk_of(l) {
                println!("{l}: {id}");
            }
        }
    }
}
