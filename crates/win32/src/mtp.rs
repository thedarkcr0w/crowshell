//! What is on a phone, camera or player that is no drive (MTP, PTP), by Windows Portable
//! Devices. Blocks, as long as the device takes: worker threads with a COM apartment only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/wpd_sdk/establishing-a-connection>
//! - <https://learn.microsoft.com/en-us/windows/win32/wpd_sdk/enumerating-content>
//! - <https://learn.microsoft.com/en-us/windows/win32/wpd_sdk/retrieving-properties-for-a-single-object>
//! - <https://learn.microsoft.com/en-us/windows/win32/wpd_sdk/transferring-an-image-or-music-file-to-a-pc>
//! - <https://learn.microsoft.com/en-us/windows/win32/wpd_sdk/transferring-an-image-or-music-file-to-the-device>

use std::io::{Read, Write};

use windows::Win32::Devices::PortableDevices::{
    IPortableDevice, IPortableDeviceContent, IPortableDeviceKeyCollection,
    IPortableDeviceProperties, IPortableDeviceValues, PortableDeviceFTM,
    PortableDeviceKeyCollection, PortableDeviceValues, WPD_CLIENT_DESIRED_ACCESS,
    WPD_CLIENT_MAJOR_VERSION, WPD_CLIENT_NAME, WPD_CLIENT_SECURITY_QUALITY_OF_SERVICE,
    WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_CONTENT_TYPE_GENERIC_FILE,
    WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_MODIFIED, WPD_OBJECT_FORMAT,
    WPD_OBJECT_FORMAT_PROPERTIES_ONLY, WPD_OBJECT_FORMAT_UNSPECIFIED, WPD_OBJECT_NAME,
    WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_PARENT_ID, WPD_OBJECT_SIZE, WPD_RESOURCE_DEFAULT,
};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Storage::FileSystem::SECURITY_IMPERSONATION;
use windows::Win32::System::Com::StructuredStorage::PropVariantToFileTime;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, STGC_DEFAULT, STGM_READ,
};
use windows::Win32::System::Variant::PSTF_UTC;
use windows::core::{PCWSTR, PWSTR};

/// The device itself: what is in it are its storages.
pub const DEVICE: &str = "DEVICE";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// A file time.
    pub modified: Option<u64>,
}

/// A device that was opened.
pub struct Phone {
    device: IPortableDevice,
    content: IPortableDeviceContent,
    properties: IPortableDeviceProperties,
    keys: IPortableDeviceKeyCollection,
}

/// Takes over a text Windows allocated.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated text that is ours, read once and freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn values() -> crate::Result<IPortableDeviceValues> {
    // SAFETY: COM is initialized on this thread, as the module asks.
    unsafe { CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) }
}

impl Phone {
    /// Opens a device by the path of its interface ([`crate::eject::Phone::path`]).
    pub fn open(path: &str) -> crate::Result<Self> {
        let w = crate::wide(path);
        let name = crate::wide("CrowShell");
        // SAFETY: COM is initialized on this thread; NUL-terminated texts that outlive the
        // calls; interfaces are released on drop.
        unsafe {
            let info = values()?;
            info.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(name.as_ptr()))?;
            info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1)?;
            // Some drivers need it.
            info.SetUnsignedIntegerValue(
                &WPD_CLIENT_SECURITY_QUALITY_OF_SERVICE,
                SECURITY_IMPERSONATION.0,
            )?;
            let device: IPortableDevice =
                CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)?;
            if device.Open(PCWSTR(w.as_ptr()), &info).is_err() {
                // One that may only be read.
                info.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, GENERIC_READ.0)?;
                device.Open(PCWSTR(w.as_ptr()), &info)?;
            }
            let content = device.Content()?;
            let properties = content.Properties()?;
            let keys: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)?;
            for k in [
                &WPD_OBJECT_NAME,
                &WPD_OBJECT_ORIGINAL_FILE_NAME,
                &WPD_OBJECT_CONTENT_TYPE,
                &WPD_OBJECT_SIZE,
                &WPD_OBJECT_DATE_MODIFIED,
            ] {
                keys.Add(k)?;
            }
            Ok(Self {
                device,
                content,
                properties,
                keys,
            })
        }
    }

    /// What is in a folder (or [`DEVICE`]), one after another; `each` says whether to go on.
    pub fn children(&self, id: &str, each: &mut dyn FnMut(Object) -> bool) -> crate::Result<()> {
        let w = crate::wide(id);
        // SAFETY: a NUL-terminated id; every id that comes back is freed by `take`.
        unsafe {
            let all = self.content.EnumObjects(0, PCWSTR(w.as_ptr()), None)?;
            loop {
                let mut ids = [PWSTR::null(); 32];
                let mut n = 0;
                all.Next(&mut ids, &mut n).ok()?;
                let found: Vec<String> = ids[..(n as usize).min(ids.len())]
                    .iter()
                    .map(|p| take(*p))
                    .collect();
                if found.is_empty() {
                    return Ok(());
                }
                for id in found {
                    // One that can't be asked is left out.
                    let Some(o) = self.object(id) else { continue };
                    if !each(o) {
                        return Ok(());
                    }
                }
            }
        }
    }

    fn object(&self, id: String) -> Option<Object> {
        let w = crate::wide(&id);
        // SAFETY: a NUL-terminated id; texts are freed by `take`; a date has nothing to free.
        unsafe {
            let v = self
                .properties
                .GetValues(PCWSTR(w.as_ptr()), &self.keys)
                .ok()?;
            let text = |k| v.GetStringValue(k).ok().map(take).filter(|t| !t.is_empty());
            let name = text(&WPD_OBJECT_ORIGINAL_FILE_NAME).or_else(|| text(&WPD_OBJECT_NAME))?;
            let kind = v.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
            let dirs = [WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT];
            let modified = v.GetValue(&WPD_OBJECT_DATE_MODIFIED).ok();
            let modified = modified.and_then(|d| PropVariantToFileTime(&d, PSTF_UTC).ok());
            Some(Object {
                is_dir: kind.is_some_and(|k| dirs.contains(&k)),
                size: v
                    .GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE)
                    .unwrap_or(0),
                modified: modified
                    .map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime))
                    .filter(|t| *t > 0),
                id,
                name,
            })
        }
    }

    /// Reads a file; `out` gets it in pieces and says whether to go on. False: it didn't.
    pub fn read(&self, id: &str, out: &mut dyn FnMut(&[u8]) -> bool) -> crate::Result<bool> {
        let w = crate::wide(id);
        let mut best = 0;
        let mut stream = None;
        // SAFETY: a NUL-terminated id; the buffer's length is passed with it.
        unsafe {
            self.content.Transfer()?.GetStream(
                PCWSTR(w.as_ptr()),
                &WPD_RESOURCE_DEFAULT,
                STGM_READ.0,
                &mut best,
                &mut stream,
            )?;
            let stream = stream.ok_or_else(crate::Error::empty)?;
            let mut buf = vec![0u8; (best as usize).clamp(64 << 10, 4 << 20)];
            loop {
                let mut n = 0;
                stream
                    .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
                    .ok()?;
                if n == 0 {
                    return Ok(true);
                }
                if !out(&buf[..n as usize]) {
                    return Ok(false);
                }
            }
        }
    }

    /// Makes a folder: its id.
    pub fn make_folder(&self, parent: &str, name: &str) -> crate::Result<String> {
        let (parent, name) = (crate::wide(parent), crate::wide(name));
        let mut id = PWSTR::null();
        // SAFETY: NUL-terminated texts that outlive the calls; the id is freed by `take`.
        unsafe {
            let v = values()?;
            v.SetStringValue(&WPD_OBJECT_PARENT_ID, PCWSTR(parent.as_ptr()))?;
            v.SetStringValue(&WPD_OBJECT_NAME, PCWSTR(name.as_ptr()))?;
            v.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, PCWSTR(name.as_ptr()))?;
            v.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_FOLDER)?;
            v.SetGuidValue(&WPD_OBJECT_FORMAT, &WPD_OBJECT_FORMAT_PROPERTIES_ONLY)?;
            self.content.CreateObjectWithPropertiesOnly(&v, &mut id)?;
        }
        Ok(take(id))
    }

    /// Writes a file of `size` bytes; `on` hears of every piece and says whether to go on.
    /// False: it didn't, and the file is not there.
    pub fn write(
        &self,
        parent: &str,
        name: &str,
        size: u64,
        from: &mut dyn Read,
        on: &mut dyn FnMut(u64) -> bool,
    ) -> crate::Result<bool> {
        let (parent, name) = (crate::wide(parent), crate::wide(name));
        let io = |e: std::io::Error| crate::fileinfo::error(e);
        let mut best = 0;
        let mut stream = None;
        // SAFETY: NUL-terminated texts that outlive the calls; no cookie is asked for; the
        // buffer's length is passed with it.
        unsafe {
            let v = values()?;
            v.SetStringValue(&WPD_OBJECT_PARENT_ID, PCWSTR(parent.as_ptr()))?;
            v.SetStringValue(&WPD_OBJECT_NAME, PCWSTR(name.as_ptr()))?;
            v.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, PCWSTR(name.as_ptr()))?;
            v.SetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE, size)?;
            v.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_GENERIC_FILE)?;
            v.SetGuidValue(&WPD_OBJECT_FORMAT, &WPD_OBJECT_FORMAT_UNSPECIFIED)?;
            self.content.CreateObjectWithPropertiesAndData(
                &v,
                &mut stream,
                &mut best,
                core::ptr::null_mut(),
            )?;
            let stream = stream.ok_or_else(crate::Error::empty)?;
            let mut buf = vec![0u8; (best as usize).clamp(64 << 10, 4 << 20)];
            loop {
                let n = from.read(&mut buf).map_err(io)?;
                if n == 0 {
                    break;
                }
                let mut at = 0;
                while at < n {
                    let mut wrote = 0;
                    let rest = &buf[at..n];
                    stream
                        .Write(rest.as_ptr().cast(), rest.len() as u32, Some(&mut wrote))
                        .ok()?;
                    if wrote == 0 {
                        return Err(crate::Error::empty());
                    }
                    at += wrote as usize;
                }
                if !on(n as u64) {
                    // What isn't committed doesn't stay.
                    let _ = stream.Revert();
                    return Ok(false);
                }
            }
            stream.Commit(STGC_DEFAULT)?;
        }
        Ok(true)
    }

    /// Copies a file into one on the disk.
    pub fn copy_out(
        &self,
        id: &str,
        to: &mut dyn Write,
        on: &mut dyn FnMut(u64) -> bool,
    ) -> crate::Result<bool> {
        let mut wrong = None;
        let whole = self.read(id, &mut |p| match to.write_all(p) {
            Ok(()) => on(p.len() as u64),
            Err(e) => {
                wrong = Some(crate::fileinfo::error(e));
                false
            }
        })?;
        match wrong {
            Some(e) => Err(e),
            None => Ok(whole),
        }
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        // SAFETY: a live interface; nothing uses the device after this.
        let _ = unsafe { self.device.Close() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever is connected; nothing is, for most. Only reads.
    #[test]
    #[ignore = "looks at what is connected"]
    fn lists_what_is_connected() {
        let _com = crate::com::init_sta().unwrap();
        for p in crate::eject::phones() {
            println!("{} {}", p.name, p.path);
            let phone = Phone::open(&p.path).unwrap();
            phone
                .children(DEVICE, &mut |o| {
                    println!("  {o:?}");
                    true
                })
                .unwrap();
        }
    }
}
