//! What there is to know about a file or drive: attributes, everything the shell's property
//! system says (a song's length, a picture's size), checksums, and where it came from. Reads
//! files: worker threads, with COM for [`details`].
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitem2-getpropertydescriptionlist>
//! - <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-proplist-fulldetails>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcrypthashdata>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/file-streams>

use std::io::Read;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_MD5_ALG_HANDLE, BCRYPT_SHA1_ALG_HANDLE,
    BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_PropList_FullDetails;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, GetDriveTypeW, GetVolumeInformationW, SetFileAttributesW,
    SetVolumeLabelW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GETPROPERTYSTOREFLAGS, GPS_BESTEFFORT, IPropertyDescription, IPropertyDescriptionList,
    IPropertyStore, PDFF_DEFAULT, PDTF_ISGROUP, PSFormatForDisplayAlloc,
};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{PCWSTR, PWSTR};

pub const READ_ONLY: u32 = 0x1;
pub const HIDDEN: u32 = 0x2;
pub const SYSTEM: u32 = 0x4;
pub const ARCHIVE: u32 = 0x20;
const REPARSE_POINT: u32 = 0x400;
const COMPRESSED: u32 = 0x800;
const ENCRYPTED: u32 = 0x4000;
/// What programs may set.
const SETTABLE: u32 = READ_ONLY | HIDDEN | SYSTEM | ARCHIVE | 0x100 | 0x1000 | 0x2000;

pub fn attributes(path: &Path) -> std::io::Result<u32> {
    use std::os::windows::fs::MetadataExt;
    Ok(std::fs::symlink_metadata(long(path))?.file_attributes())
}

/// Turns attributes on and off.
pub fn set_attributes(path: &Path, on: u32, off: u32) -> crate::Result<()> {
    let now = attributes(path).map_err(error)?;
    let want = (now & SETTABLE & !off) | on;
    if want == now & SETTABLE {
        return Ok(());
    }
    let w = long_wide(path);
    let want = if want == 0 { 0x80 } else { want };
    // SAFETY: NUL-terminated path that outlives the call.
    unsafe { SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(want)) }
}

/// The attributes that are not shown as check boxes, in words.
pub fn attribute_words(a: u32) -> Vec<&'static str> {
    let all = [
        (SYSTEM, "part of Windows"),
        (COMPRESSED, "compressed"),
        (ENCRYPTED, "encrypted"),
        (REPARSE_POINT, "a link or online"),
    ];
    let on = all.iter().filter(|(bit, _)| a & bit != 0);
    on.map(|(_, word)| *word).collect()
}

/// An I/O error as a Windows one.
pub fn error(e: std::io::Error) -> crate::Error {
    match e.raw_os_error() {
        Some(c) => windows::Win32::Foundation::WIN32_ERROR(c as u32)
            .to_hresult()
            .into(),
        None => crate::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()),
    }
}

/// The path in the form that may be longer than 260 characters.
/// <https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation>
pub fn long(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if s.starts_with(r"\\?\") || s.starts_with(r"\\.\") {
        return p.to_path_buf();
    }
    // That form is taken as it is: without "." and "..". A path that is whole already is not
    // given to Windows, which would leave out a dot or a space at the end of a name: of a file
    // "x." that would make another one, "x".
    let p = if is_whole(&s) {
        p.to_path_buf()
    } else {
        std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
    };
    let s = p.to_string_lossy();
    if s.starts_with(r"\\") {
        with(r"\\?\UNC\", &p, 2)
    } else if s.get(1..3) == Some(":\\") {
        with(r"\\?\", &p, 0)
    } else {
        p
    }
}

/// A [`long`] path for Windows: as it is, also where that is no text.
pub(crate) fn long_wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    long(p).as_os_str().encode_wide().chain([0]).collect()
}

/// A path with another beginning than its first few characters. (What is in it may be no
/// text: then it would be another path as one.)
fn with(begin: &str, p: &Path, skip: usize) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let rest: Vec<u16> = p.as_os_str().encode_wide().skip(skip).collect();
    let mut out = std::ffi::OsString::from(begin);
    out.push(std::ffi::OsString::from_wide(&rest));
    out.into()
}

/// Whether a path is from a drive or share on, with nothing in it that has to be worked out.
fn is_whole(s: &str) -> bool {
    let rest = match s.strip_prefix(r"\\") {
        Some(rest) => rest,
        None => match s.as_bytes() {
            [c, b':', b'\\', ..] if c.is_ascii_alphabetic() => &s[3..],
            _ => return false,
        },
    };
    let odd = |part: &str| matches!(part, "" | "." | "..");
    !rest.contains('/') && !rest.strip_suffix('\\').unwrap_or(rest).split('\\').any(odd)
}

/// Whether a name in a path ends with a dot or a space, or is no text. There are such files
/// (other systems make them), but most of Windows takes their names for others, without: only
/// a [`long`] path leads there.
pub fn is_odd(p: &Path) -> bool {
    p.components().any(|c| match c {
        std::path::Component::Normal(n) => n.to_str().is_none_or(|n| n.ends_with(['.', ' '])),
        _ => false,
    })
}

/// The path as people know it.
pub fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if s.starts_with(r"\\?\UNC\") {
        with(r"\\", p, 8)
    } else if s.starts_with(r"\\?\") {
        with("", p, 4)
    } else {
        p.to_path_buf()
    }
}

// --- From the internet ------------------------------------------------------------------------

fn zone_stream(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(":Zone.Identifier");
    s.into()
}

/// The zone the file is marked as being from, when it isn't trusted: 3 is the internet.
pub fn zone(path: &Path) -> Option<u32> {
    let mark = std::fs::read(zone_stream(path)).unwrap_or_default();
    let mark = String::from_utf8_lossy(&mark);
    mark.lines()
        .filter_map(|l| l.trim().strip_prefix("ZoneId="))
        .filter_map(|z| z.trim().parse().ok())
        .find(|z| *z >= 3)
}

/// Whether the file is marked as one from the internet (or another zone that is not trusted).
pub fn from_internet(path: &Path) -> bool {
    zone(path).is_some()
}

/// Marks a file that is there as being from a [`zone`]: Windows then asks before it runs it.
pub fn mark(path: &Path, zone: u32) -> std::io::Result<()> {
    std::fs::write(
        zone_stream(path),
        format!("[ZoneTransfer]\r\nZoneId={zone}\r\n"),
    )
}

/// Takes the mark off.
pub fn unblock(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(zone_stream(path))
}

// --- Drives -----------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub label: String,
    /// "NTFS", "exFAT".
    pub system: String,
    pub serial: u32,
    /// "Local disk", "USB drive".
    pub kind: &'static str,
}

/// What a drive ("D:\") is. `None` when nothing is in it.
pub fn volume(root: &str) -> Option<Volume> {
    let w = crate::wide(root);
    let (mut label, mut system) = ([0u16; 261], [0u16; 261]);
    let mut serial = 0;
    // SAFETY: NUL-terminated root; the buffers are passed with their lengths and outlive the
    // calls.
    let kind = unsafe {
        GetVolumeInformationW(
            PCWSTR(w.as_ptr()),
            Some(&mut label),
            Some(&mut serial),
            None,
            None,
            Some(&mut system),
        )
        .ok()?;
        GetDriveTypeW(PCWSTR(w.as_ptr()))
    };
    let text = |b: &[u16]| {
        let n = b.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&b[..n])
    };
    Some(Volume {
        label: text(&label),
        system: text(&system),
        serial,
        kind: match kind {
            2 => "Removable drive",
            3 => "Local disk",
            4 => "Network drive",
            5 => "CD or DVD drive",
            6 => "RAM disk",
            _ => "Drive",
        },
    })
}

/// Whether deleted files of a drive ("D:\") can go to the Recycle Bin: disks in the PC have
/// one; sticks, network and optical drives don't.
pub fn has_recycle_bin(root: &str) -> bool {
    let w = crate::wide(root);
    // SAFETY: NUL-terminated root that outlives the call.
    unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) == 3 }
}

/// Names a drive. Administrators only, for disks that stay in the PC.
pub fn set_label(root: &str, label: &str) -> crate::Result<()> {
    let (r, l) = (crate::wide(root), crate::wide(label));
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { SetVolumeLabelW(PCWSTR(r.as_ptr()), PCWSTR(l.as_ptr())) }
}

// --- Details ----------------------------------------------------------------------------------

/// What the shell knows under one heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub title: String,
    pub facts: Vec<(String, String)>,
}

/// A string the shell allocated, without the invisible direction marks in its dates.
fn take(p: crate::Result<PWSTR>) -> Option<String> {
    let p = p.ok()?;
    // SAFETY: CoTaskMemAlloc'd by the shell; read once and freed once.
    let s = unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s?
    };
    let s: String = s
        .chars()
        .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'))
        .collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// One thing Windows can say about a file, by its name ("System.Media.Duration"), as it shows
/// it.
pub fn property(path: &Path, name: &str) -> Option<String> {
    use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
    let (w, name) = (crate::wide(&path.to_string_lossy()), crate::wide(name));
    let mut key = PROPERTYKEY::default();
    // SAFETY: COM is initialized on this thread; NUL-terminated strings; the interface is
    // released on drop, and the value cleared once.
    unsafe {
        PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key).ok()?;
        let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let mut v = item.GetProperty(&key).ok()?;
        let text = take(PSFormatForDisplayAlloc(&key, &v, PDFF_DEFAULT));
        let _ = PropVariantClear(&mut v);
        text
    }
}

/// Everything Windows can say about a file beyond its name, dates and size, as on the Details
/// page of its own property sheet.
pub fn details(path: &Path) -> Vec<Group> {
    let w = crate::wide(&path.to_string_lossy());
    let mut out: Vec<Group> = Vec::new();
    // SAFETY: COM is initialized on this thread; a NUL-terminated path; interfaces are
    // released on drop, and values cleared once.
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(PCWSTR(w.as_ptr()), None)
        else {
            return out;
        };
        let Ok(list) =
            item.GetPropertyDescriptionList::<IPropertyDescriptionList>(&PKEY_PropList_FullDetails)
        else {
            return out;
        };
        let store: IPropertyStore = match item.GetPropertyStore(GETPROPERTYSTOREFLAGS(0)) {
            Ok(s) => s,
            Err(_) => match item.GetPropertyStore(GPS_BESTEFFORT) {
                Ok(s) => s,
                Err(_) => return out,
            },
        };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(d) = list.GetAt::<IPropertyDescription>(i) else {
                continue;
            };
            let name = take(d.GetDisplayName());
            if d.GetTypeFlags(PDTF_ISGROUP)
                .is_ok_and(|f| f.0 & PDTF_ISGROUP.0 != 0)
            {
                out.push(Group {
                    title: name.unwrap_or_default(),
                    facts: Vec::new(),
                });
                continue;
            }
            let mut key = PROPERTYKEY::default();
            if d.GetPropertyKey(&mut key).is_err() {
                continue;
            }
            let Ok(mut v) = store.GetValue(&key) else {
                continue;
            };
            let value = take(PSFormatForDisplayAlloc(&key, &v, PDFF_DEFAULT));
            let _ = PropVariantClear(&mut v);
            let (Some(name), Some(value)) = (name, value) else {
                continue;
            };
            match out.last_mut() {
                Some(g) => g.facts.push((name, value)),
                None => out.push(Group {
                    title: String::new(),
                    facts: vec![(name, value)],
                }),
            }
        }
    }
    out.retain(|g| !g.facts.is_empty());
    // The last one is the file itself, which the General page is about.
    if out.last().is_some_and(|g| {
        let mut values = g.facts.iter().map(|(_, v)| v);
        values.any(|v| path.file_name().is_some_and(|n| n.to_string_lossy() == **v))
    }) {
        out.pop();
    }
    out
}

// --- Checksums --------------------------------------------------------------------------------

struct Hash(BCRYPT_HASH_HANDLE);

impl Hash {
    fn new(kind: BCRYPT_ALG_HANDLE) -> crate::Result<Self> {
        let mut h = BCRYPT_HASH_HANDLE::default();
        // SAFETY: one of the algorithms that are always there; BCrypt allocates the object.
        unsafe { BCryptCreateHash(kind, &mut h, None, None, 0) }.ok()?;
        Ok(Self(h))
    }

    fn add(&self, data: &[u8]) -> crate::Result<()> {
        // SAFETY: a live hash object.
        unsafe { BCryptHashData(self.0, data, 0) }.ok()
    }

    /// The checksum, of `n` bytes, in hexadecimal.
    fn finish(self, n: usize) -> crate::Result<String> {
        let mut out = vec![0u8; n];
        // SAFETY: a live hash object; `out` is as long as its algorithm's hash.
        unsafe { BCryptFinishHash(self.0, &mut out, 0) }.ok()?;
        Ok(out.iter().map(|b| format!("{b:02x}")).collect())
    }
}

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: created in `new`, destroyed once.
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

/// A file's SHA-256, far quicker than all three of [`hashes`]. `on` hears how many bytes are
/// done and may stop it (`None`).
pub fn sha256(path: &Path, on: impl Fn(u64) -> bool) -> crate::Result<Option<String>> {
    let hash = Hash::new(BCRYPT_SHA256_ALG_HANDLE)?;
    let mut file = std::fs::File::open(long(path)).map_err(error)?;
    let mut buf = vec![0u8; 4 << 20];
    let mut done = 0;
    loop {
        let n = file.read(&mut buf).map_err(error)?;
        if n == 0 {
            return hash.finish(32).map(Some);
        }
        hash.add(&buf[..n])?;
        done += n as u64;
        if !on(done) {
            return Ok(None);
        }
    }
}

/// A file's MD5, SHA-1 and SHA-256. `on` hears how many bytes are done and may stop it
/// (`None`).
pub fn hashes(path: &Path, on: impl Fn(u64) -> bool) -> crate::Result<Option<[String; 3]>> {
    let kinds = [
        (BCRYPT_MD5_ALG_HANDLE, 16),
        (BCRYPT_SHA1_ALG_HANDLE, 20),
        (BCRYPT_SHA256_ALG_HANDLE, 32),
    ];
    let mut all = Vec::new();
    for (k, n) in kinds {
        all.push((Hash::new(k)?, n));
    }
    let mut file = std::fs::File::open(long(path)).map_err(error)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0;
    loop {
        let n = file.read(&mut buf).map_err(error)?;
        if n == 0 {
            break;
        }
        for (h, _) in &all {
            h.add(&buf[..n])?;
        }
        done += n as u64;
        if !on(done) {
            return Ok(None);
        }
    }
    let mut out = [const { String::new() }; 3];
    for (s, (h, n)) in out.iter_mut().zip(all) {
        *s = h.finish(n)?;
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        let f = std::env::temp_dir().join(format!("crow-hash-{}", std::process::id()));
        std::fs::write(&f, b"abc").unwrap();
        let h = hashes(&f, |_| true).unwrap().unwrap();
        assert_eq!(h[0], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(h[1], "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            h[2],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256(&f, |_| true).unwrap().unwrap(), h[2]);
        assert_eq!(hashes(&f, |_| false).unwrap(), None);
        // The mark of the internet, and attributes.
        assert!(!from_internet(&f));
        std::fs::write(zone_stream(&f), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        assert!(from_internet(&f));
        unblock(&f).unwrap();
        assert!(!from_internet(&f));
        set_attributes(&f, HIDDEN | READ_ONLY, 0).unwrap();
        assert_eq!(attributes(&f).unwrap() & 3, 3);
        set_attributes(&f, 0, HIDDEN | READ_ONLY | ARCHIVE).unwrap();
        assert_eq!(attributes(&f).unwrap() & 3, 0);
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn long_paths() {
        let l = |s: &str| long(Path::new(s)).to_string_lossy().into_owned();
        assert_eq!(l(r"C:\a\b"), r"\\?\C:\a\b");
        assert_eq!(l(r"C:\a/.\x\..\b"), r"\\?\C:\a\b");
        assert_eq!(l(r"\\srv\x"), r"\\?\UNC\srv\x");
        assert_eq!(l(r"\\?\C:\a"), r"\\?\C:\a");
        // Names only such a path can say, which are not to become others.
        for p in [r"C:\a\x.", r"C:\a\x ", r"C:\a .\x", r"C:\a\nul"] {
            assert_eq!(l(p), format!(r"\\?\{p}"));
        }
        assert_eq!(l(r"C:\"), r"\\?\C:\");
        assert_eq!(l(r"C:\a\\b"), r"\\?\C:\a\b");
        assert!(is_odd(Path::new(r"C:\a.\b")) && is_odd(Path::new(r"\\?\C:\a ")));
        assert!(!is_odd(Path::new(r"C:\a.b\..\c")));
        for p in [r"C:\a\b", r"\\srv\x"] {
            assert_eq!(plain(&long(Path::new(p))), Path::new(p));
        }
    }

    #[test]
    fn windows_drive() {
        let v = volume("C:\\").unwrap();
        assert!(!v.system.is_empty());
        assert!(has_recycle_bin("C:\\"));
    }

    #[test]
    fn programs_have_details() {
        let _com = crate::com::init_sta().unwrap();
        let g = details(Path::new(r"C:\Windows\System32\notepad.exe"));
        assert!(g.iter().any(|g| !g.facts.is_empty()), "{g:?}");
    }
}
