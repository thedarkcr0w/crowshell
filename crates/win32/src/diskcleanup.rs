//! What Windows leaves behind on a drive, and cleaning it up: the handlers that Disk Cleanup
//! works with, which are listed in the registry and know themselves what may go.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/lwef/disk-cleanup>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/emptyvc/nn-emptyvc-iemptyvolumecache>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/emptyvc/nn-emptyvc-iemptyvolumecache2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/emptyvc/nn-emptyvc-iemptyvolumecachecallback>
//!
//! Needs a single-threaded apartment, and time; most handlers only find something as an
//! administrator. In a helper.

use windows::Win32::Foundation::{ERROR_SUCCESS, S_OK};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows::Win32::UI::LegacyWindowsEnvironmentFeatures::{
    EMPTY_VOLUME_CACHE_FLAGS, EVCF_REMOVEFROMLIST, EVCF_SETTINGSMODE, IEmptyVolumeCache,
    IEmptyVolumeCache2, IEmptyVolumeCacheCallBack, IEmptyVolumeCacheCallBack_Impl,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR, implement};

use crate::sysinfo::reg_string;

const LIST: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches";

/// Handlers that are left alone: what they remove is the user's, or Windows' language, or
/// has a place of its own in CrowShell.
const NEVER: [&str; 6] = [
    "DownloadsFolder",
    "Recycle Bin",
    "User file versions",
    "Language Pack",
    "Offline Pages Files",
    "Temporary Sync Files",
];

/// Something that can be cleaned up.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Leftover {
    /// The name of its key, for [`clean`].
    pub key: String,
    /// In the user's language.
    pub name: String,
    pub about: String,
    pub bytes: u64,
}

#[implement(IEmptyVolumeCacheCallBack)]
struct Go;

impl IEmptyVolumeCacheCallBack_Impl for Go_Impl {
    fn ScanProgress(&self, _used: u64, _flags: u32, _status: &PCWSTR) -> crate::Result<()> {
        Ok(())
    }

    fn PurgeProgress(
        &self,
        _freed: u64,
        _to_free: u64,
        _flags: u32,
        _status: &PCWSTR,
    ) -> crate::Result<()> {
        Ok(())
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by us; closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn open(path: &str) -> crate::Result<Key> {
    let w = crate::wide(path);
    let mut k = HKEY::default();
    // SAFETY: a well-known root, a NUL-terminated path.
    match unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(w.as_ptr()),
            None,
            KEY_READ,
            &mut k,
        )
    } {
        ERROR_SUCCESS => Ok(Key(k)),
        e => Err(e.to_hresult().into()),
    }
}

/// A string a handler gave us, which is ours to free.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string from CoTaskMemAlloc, read once and freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast()));
        s
    }
}

/// A handler that has something to say about the drive, with its name and description.
struct Handler {
    cache: IEmptyVolumeCache,
    name: String,
    about: String,
    _key: Key,
}

impl Drop for Handler {
    fn drop(&mut self) {
        // SAFETY: a live handler, told once that we are done.
        let _ = unsafe { self.cache.Deactivate() };
    }
}

/// Starts the handler `name` for `drive` ("C:\"): `None` when it has nothing there.
fn start(name: &str, drive: &str) -> crate::Result<Option<Handler>> {
    let path = format!(r"{LIST}\{name}");
    let key = open(&path)?;
    let text = |v: &str| reg_string(HKEY_LOCAL_MACHINE, &path, v).unwrap_or_default();
    let id = reg_string(HKEY_LOCAL_MACHINE, &path, "").unwrap_or_default();
    let id = GUID::try_from(id.trim_matches(['{', '}']))?;
    let (volume, keyname) = (crate::wide(drive), crate::wide(name));
    let (mut display, mut about, mut button) = (PWSTR::null(), PWSTR::null(), PWSTR::null());
    let mut flags = EMPTY_VOLUME_CACHE_FLAGS(0);
    // SAFETY: COM is there (the module's contract); all strings and out-pointers outlive the
    // calls, and the key stays open for as long as the handler.
    let (hr, cache) = unsafe {
        let cache: IEmptyVolumeCache = CoCreateInstance(&id, None, CLSCTX_INPROC_SERVER)?;
        let volume = PCWSTR(volume.as_ptr());
        let hr = match cache.cast::<IEmptyVolumeCache2>() {
            // Called as they are: S_FALSE, "nothing here", is a success.
            Ok(two) => (Interface::vtable(&two).InitializeEx)(
                two.as_raw(),
                key.0,
                volume,
                PCWSTR(keyname.as_ptr()),
                &mut display,
                &mut about,
                &mut button,
                &mut flags,
            ),
            Err(_) => (Interface::vtable(&cache).Initialize)(
                cache.as_raw(),
                key.0,
                volume,
                &mut display,
                &mut about,
                &mut flags,
            ),
        };
        (hr, cache)
    };
    let (display, about, _) = (take(display), take(about), take(button));
    hr.ok()?;
    let first = |a: String, b: String| if a.is_empty() { b } else { a };
    let mut shown = first(display, text("Display"));
    if shown.is_empty() || shown.starts_with('@') {
        shown = name.to_string();
    }
    let h = Handler {
        cache,
        name: shown,
        about: Some(first(about, text("Description")))
            .filter(|a| !a.starts_with('@'))
            .unwrap_or_default(),
        _key: key,
    };
    let settings = flags.0 & EVCF_SETTINGSMODE.0 != 0;
    let gone = flags.0 & EVCF_REMOVEFROMLIST.0 != 0 && hr != S_OK;
    Ok((hr == S_OK && !settings && !gone).then_some(h))
}

impl Handler {
    fn size(&self) -> crate::Result<u64> {
        let go: IEmptyVolumeCacheCallBack = Go.into();
        let mut bytes = 0u64;
        // SAFETY: a live handler; `bytes` outlives the call.
        unsafe { self.cache.GetSpaceUsed(&mut bytes, &go)? };
        Ok(bytes)
    }
}

/// The names of all handlers that may be used.
fn names() -> Vec<String> {
    let mut v = crate::installed::subkeys(HKEY_LOCAL_MACHINE, LIST);
    v.retain(|n| !NEVER.iter().any(|x| x.eq_ignore_ascii_case(n)));
    v
}

/// What can be cleaned up on `drive` ("C:\"); each is told to `each` as it is found.
pub fn find(drive: &str, mut each: impl FnMut(Leftover)) {
    for key in names() {
        let Ok(Some(h)) = start(&key, drive) else {
            continue;
        };
        let Some(bytes) = h.size().ok().filter(|b| *b > 0) else {
            continue;
        };
        let (name, about) = (h.name.clone(), h.about.clone());
        each(Leftover {
            key,
            name,
            about,
            bytes,
        });
    }
}

/// Cleans up what the handler `key` finds on `drive`: how much that was.
pub fn clean(key: &str, drive: &str) -> crate::Result<u64> {
    if !names().iter().any(|n| n == key) {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let Some(h) = start(key, drive)? else {
        return Ok(0);
    };
    let bytes = h.size()?;
    let go: IEmptyVolumeCacheCallBack = Go.into();
    // SAFETY: a live handler, which measured before it is told to clean, as documented.
    unsafe { h.cache.Purge(bytes, &go)? };
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only looks at the registry.
    #[test]
    fn leaves_the_users_files_alone() {
        let n = names();
        assert!(!n.is_empty());
        assert!(
            !n.iter()
                .any(|n| n == "DownloadsFolder" || n == "Recycle Bin")
        );
        let no = clean("DownloadsFolder", "C:\\");
        assert!(no.is_err());
    }

    /// Measures only.
    #[test]
    #[ignore]
    fn measures_leftovers() {
        let _com = crate::com::init_sta().unwrap();
        find("C:\\", |l| println!("{l:?}"));
    }
}
