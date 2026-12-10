//! Disk images: an ISO, VHD or VHDX file as a drive, and back; new VHDX files; and ejecting
//! what can be ejected. Blocks: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-openvirtualdisk>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-attachvirtualdisk>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-createvirtualdisk>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-getstoragedependencyinformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_eject_media>
//!
//! An ISO needs no rights; a VHD an administrator, as everywhere in Windows.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING,
};
use windows::Win32::Storage::Vhd::{
    ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME, ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY,
    AttachVirtualDisk, CREATE_VIRTUAL_DISK_FLAG_NONE, CREATE_VIRTUAL_DISK_PARAMETERS,
    CREATE_VIRTUAL_DISK_PARAMETERS_0, CREATE_VIRTUAL_DISK_PARAMETERS_0_1,
    CREATE_VIRTUAL_DISK_VERSION_2, CreateVirtualDisk, DETACH_VIRTUAL_DISK_FLAG_NONE,
    DetachVirtualDisk, GET_STORAGE_DEPENDENCY_FLAG_DISK_HANDLE,
    GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES, GetStorageDependencyInformation,
    GetVirtualDiskPhysicalPath, OPEN_VIRTUAL_DISK_FLAG_NONE, OpenVirtualDisk,
    STORAGE_DEPENDENCY_INFO, STORAGE_DEPENDENCY_INFO_TYPE_2, STORAGE_DEPENDENCY_INFO_VERSION_2,
    VIRTUAL_DISK_ACCESS_ATTACH_RO, VIRTUAL_DISK_ACCESS_ATTACH_RW, VIRTUAL_DISK_ACCESS_DETACH,
    VIRTUAL_DISK_ACCESS_GET_INFO, VIRTUAL_DISK_ACCESS_MASK, VIRTUAL_DISK_ACCESS_NONE,
    VIRTUAL_STORAGE_TYPE, VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VIRTUAL_STORAGE_TYPE_DEVICE_VHD,
    VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_EJECT_MEDIA,
    IOCTL_STORAGE_GET_DEVICE_NUMBER,
};
use windows::core::{PCWSTR, PWSTR};

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned and open; closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn check(e: WIN32_ERROR) -> crate::Result<()> {
    match e {
        ERROR_SUCCESS => Ok(()),
        e => Err(e.to_hresult().into()),
    }
}

/// What kind of image a file is, by its name.
fn device(path: &str) -> Option<u32> {
    let ext = Path::new(path)
        .extension()?
        .to_string_lossy()
        .to_lowercase();
    match ext.as_str() {
        "iso" | "img" => Some(VIRTUAL_STORAGE_TYPE_DEVICE_ISO),
        "vhd" => Some(VIRTUAL_STORAGE_TYPE_DEVICE_VHD),
        "vhdx" => Some(VIRTUAL_STORAGE_TYPE_DEVICE_VHDX),
        _ => None,
    }
}

/// The file is a disk image, by its name.
pub fn is_image(path: &str) -> bool {
    device(path).is_some()
}

/// Making the file a drive needs no administrator.
pub fn is_disc(path: &str) -> bool {
    device(path) == Some(VIRTUAL_STORAGE_TYPE_DEVICE_ISO)
}

fn storage(path: &str) -> crate::Result<VIRTUAL_STORAGE_TYPE> {
    Ok(VIRTUAL_STORAGE_TYPE {
        DeviceId: device(path).ok_or(windows::Win32::Foundation::E_INVALIDARG)?,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    })
}

fn open(path: &str, access: VIRTUAL_DISK_ACCESS_MASK) -> crate::Result<Handle> {
    let kind = storage(path)?;
    let w = crate::wide(path);
    let mut h = HANDLE::default();
    // SAFETY: NUL-terminated path; the out-pointer outlives the call; no parameters, which
    // is allowed for this access.
    check(unsafe {
        OpenVirtualDisk(
            &kind,
            PCWSTR(w.as_ptr()),
            access,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            None,
            &mut h,
        )
    })?;
    Ok(Handle(h))
}

/// Makes the image a drive, until it is taken out again or Windows restarts. An ISO can only
/// be read; a VHD is written to as well unless `read_only`.
pub fn attach(path: &str, read_only: bool) -> crate::Result<()> {
    let read_only = read_only || is_disc(path);
    let mut access = VIRTUAL_DISK_ACCESS_GET_INFO | VIRTUAL_DISK_ACCESS_DETACH;
    let mut flags = ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME;
    if read_only {
        access |= VIRTUAL_DISK_ACCESS_ATTACH_RO;
        flags |= ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY;
    } else {
        access |= VIRTUAL_DISK_ACCESS_ATTACH_RW;
    }
    let h = open(path, access)?;
    // SAFETY: an open image; no parameters or security descriptor of our own.
    check(unsafe { AttachVirtualDisk(h.0, None, flags, 0, None, None) })
}

/// Takes the drive of an image out.
pub fn detach(path: &str) -> crate::Result<()> {
    let h = open(path, VIRTUAL_DISK_ACCESS_DETACH)?;
    // SAFETY: an open image.
    check(unsafe { DetachVirtualDisk(h.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) })
}

/// The device an attached image is: "\\.\CDROM1".
fn device_of(path: &str) -> crate::Result<String> {
    let h = open(path, VIRTUAL_DISK_ACCESS_GET_INFO)?;
    let mut buf = [0u16; 260];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: the buffer and its size in bytes go together.
    check(unsafe { GetVirtualDiskPhysicalPath(h.0, &mut bytes, PWSTR(buf.as_mut_ptr())) })?;
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Ok(String::from_utf16_lossy(&buf[..n]))
}

fn device_handle(
    path: &str,
    access: u32,
    flags: FILE_FLAGS_AND_ATTRIBUTES,
) -> crate::Result<Handle> {
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; no security attributes or template.
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    }
    .map(Handle)
}

fn control(h: &Handle, code: u32, out: &mut [u32]) -> crate::Result<()> {
    let mut n = 0u32;
    let room = size_of_val(out) as u32;
    // SAFETY: an open device; the output buffer and its size go together; synchronous.
    unsafe {
        DeviceIoControl(
            h.0,
            code,
            None,
            0,
            (!out.is_empty()).then_some(out.as_mut_ptr().cast()),
            room,
            Some(&mut n),
            None,
        )
    }
}

/// What tells a device from all others: its kind and its number (`STORAGE_DEVICE_NUMBER`).
fn number(path: &str) -> Option<[u32; 2]> {
    let h = device_handle(path, 0, FILE_FLAGS_AND_ATTRIBUTES(0)).ok()?;
    let mut out = [0u32; 3];
    control(&h, IOCTL_STORAGE_GET_DEVICE_NUMBER, &mut out).ok()?;
    Some([out[0], out[1]])
}

/// The drive letters of an attached image. Windows gives them in its own time: waits for
/// the first up to `wait`.
pub fn letters(path: &str, wait: Duration) -> Vec<char> {
    let Some(device) = device_of(path).ok().and_then(|d| number(&d)) else {
        return Vec::new();
    };
    let until = Instant::now() + wait;
    loop {
        // SAFETY: no arguments.
        let mask = unsafe { GetLogicalDrives() };
        let found: Vec<char> = ('C'..='Z')
            .filter(|c| mask >> (*c as u32 - 'A' as u32) & 1 == 1)
            .filter(|c| number(&format!(r"\\.\{c}:")) == Some(device))
            .collect();
        if !found.is_empty() || Instant::now() >= until {
            return found;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// The image file behind physical drive `disk`, if there is one.
pub fn file_behind(disk: u32) -> Option<String> {
    let path = format!(r"\\.\PhysicalDrive{disk}");
    let h = device_handle(&path, GENERIC_READ.0, FILE_FLAG_BACKUP_SEMANTICS).ok()?;
    let mut buf = vec![0u64; 1024];
    let room = (buf.len() * 8) as u32;
    let info = buf.as_mut_ptr().cast::<STORAGE_DEPENDENCY_INFO>();
    // SAFETY: a buffer aligned for the structure, with its size; the version that is asked
    // for is set first, as documented. The strings it points to lie in the buffer.
    unsafe {
        (*info).Version = STORAGE_DEPENDENCY_INFO_VERSION_2;
        check(GetStorageDependencyInformation(
            h.0,
            GET_STORAGE_DEPENDENCY_FLAG_DISK_HANDLE | GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES,
            room,
            info,
            None,
        ))
        .ok()?;
        if (*info).NumberEntries == 0 {
            return None;
        }
        let first = (&raw const (*info).Anonymous).cast::<STORAGE_DEPENDENCY_INFO_TYPE_2>();
        let volume = (*first).HostVolumeName.to_string().ok()?;
        let file = (*first).DependentVolumeRelativePath.to_string().ok()?;
        Some(format!("{}{file}", volume.trim_end_matches('\\')))
    }
}

/// Makes a new VHDX file of at most `bytes`, which grows as it is filled. Nothing that
/// exists is written over.
pub fn create(path: &str, bytes: u64) -> crate::Result<()> {
    let kind = VIRTUAL_STORAGE_TYPE {
        DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let w = crate::wide(path);
    let wants = CREATE_VIRTUAL_DISK_PARAMETERS {
        Version: CREATE_VIRTUAL_DISK_VERSION_2,
        Anonymous: CREATE_VIRTUAL_DISK_PARAMETERS_0 {
            Version2: CREATE_VIRTUAL_DISK_PARAMETERS_0_1 {
                // In whole megabytes, as it has to be.
                MaximumSize: bytes >> 20 << 20,
                SectorSizeInBytes: 512,
                ..Default::default()
            },
        },
    };
    let mut h = HANDLE::default();
    // SAFETY: NUL-terminated path; the parameters of the version they say; the handle is
    // closed below.
    check(unsafe {
        CreateVirtualDisk(
            &kind,
            PCWSTR(w.as_ptr()),
            VIRTUAL_DISK_ACCESS_NONE,
            None,
            CREATE_VIRTUAL_DISK_FLAG_NONE,
            0,
            &wants,
            None,
            &mut h,
        )
    })?;
    drop(Handle(h));
    Ok(())
}

// What GetDriveTypeW says (fileapi.h).
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_CDROM: u32 = 5;

fn drive_type(letter: char) -> u32 {
    let w = crate::wide(&format!("{letter}:\\"));
    // SAFETY: a NUL-terminated root.
    unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) }
}

/// The drive is a disc or a removable one.
pub fn can_eject(letter: char) -> bool {
    matches!(drive_type(letter), DRIVE_REMOVABLE | DRIVE_CDROM)
}

/// Ejects a drive that can be: a disc, the drive of an ISO, a USB stick. Fails when
/// something on it is in use.
pub fn eject(letter: char) -> crate::Result<()> {
    let path = format!(r"\\.\{letter}:");
    let no = FILE_FLAGS_AND_ATTRIBUTES(0);
    if drive_type(letter) == DRIVE_CDROM {
        let h = device_handle(&path, GENERIC_READ.0, no)?;
        return control(&h, IOCTL_STORAGE_EJECT_MEDIA, &mut []);
    }
    let h = device_handle(&path, GENERIC_READ.0 | GENERIC_WRITE.0, no)?;
    // Nobody may have a file open; then Windows lets go of it.
    control(&h, FSCTL_LOCK_VOLUME, &mut [])?;
    control(&h, FSCTL_DISMOUNT_VOLUME, &mut [])?;
    control(&h, IOCTL_STORAGE_EJECT_MEDIA, &mut [])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_images_by_their_names() {
        assert!(is_image(r"C:\a\Windows.ISO") && is_disc(r"C:\a\Windows.ISO"));
        assert!(is_image("x.vhdx") && !is_disc("x.vhdx"));
        assert!(!is_image("iso") && !is_image(r"C:\a.iso\b.txt"));
    }

    /// A file of our own in the temporary folder, which is not attached.
    #[test]
    fn makes_a_vhdx() {
        let p = std::env::temp_dir().join(format!("crow-{}.vhdx", std::process::id()));
        let path = p.to_string_lossy().into_owned();
        create(&path, 64 << 20).unwrap();
        assert!(p.metadata().unwrap().len() < 64 << 20);
        assert!(create(&path, 64 << 20).is_err(), "never over another");
        assert!(letters(&path, Duration::ZERO).is_empty());
        std::fs::remove_file(p).unwrap();
    }
}
