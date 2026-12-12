//! What Windows 7's details pane showed of a file and let the user change in place: Title,
//! Authors, Tags, Rating, Comments; a song's Artist, Album, Year, Genre and Track; a photo's
//! Date taken. Which ones a kind of file has is Windows' own list for that pane
//! (`System.PropList.PreviewDetails`, read from the file's association); what may be changed
//! is what its property handler says it can write. Written through the handler (which writes
//! a copy and puts it in place of the file, so that it stays whole), as Explorer did.
//! Reads and writes files: worker threads with COM only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-proplist-previewdetails>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nn-propsys-ipropertystorecapabilities>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nf-propsys-ipropertydescription-getedittinvitation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nf-propsys-ipropertystore-commit>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propvarutil/nf-propvarutil-initpropvariantfromstringasvector>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-vardatefromstr>

use std::path::Path;

use windows::Win32::Foundation::{
    E_FAIL, ERROR_FILE_READ_ONLY, FILETIME, PROPERTYKEY, S_FALSE, SYSTEMTIME,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_PropList_PreviewDetails;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{
    InitPropVariantFromFileTime, InitPropVariantFromStringAsVector, PROPVARIANT, PropVariantClear,
    PropVariantToStringAlloc, PropVariantToUInt64,
};
use windows::Win32::System::Ole::VarDateFromStr;
use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
use windows::Win32::System::Variant::VariantTimeToSystemTime;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, GPS_READWRITE, IPropertyDescription, IPropertyDescriptionList, IPropertyStore,
    IPropertyStoreCapabilities, PDDT_DATETIME, PDDT_NUMBER, PDDT_STRING, PDFF_DEFAULT,
    PDTF_ISINNATE, PDTF_MULTIPLEVALUES, PSCoerceToCanonicalValue, PSFormatForDisplayAlloc,
    PSGetPropertyDescription, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName,
};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{Interface, PCWSTR, PWSTR};

/// What a value is, and so how it is changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// One line of text.
    Text,
    /// Several, apart by semicolons (Tags, Authors, Artist).
    Several,
    /// A whole number (Year, Track).
    Number,
    /// A date and time (Date taken).
    Date,
    /// Windows' stars.
    Stars,
    /// Only shown (Length, Bit rate, Camera model).
    Shown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    /// Windows' name of it: "System.Title".
    pub name: String,
    /// As Windows calls it: "Title".
    pub label: String,
    /// As Windows shows it ("" when there is none).
    pub shown: String,
    /// As it is changed: several apart by "; ", numbers in digits, dates as shown.
    pub text: String,
    /// Windows' stars, 0 for none, else 1 to 99 (1, 25, 50, 75, 99 for one to five).
    pub stars: u32,
    pub look: Look,
    /// What Windows says where there is none yet: "Add a tag".
    pub invitation: String,
    /// The file's handler can write it, and the file may be written.
    pub writable: bool,
}

/// A new value.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// As [`Detail::text`]; empty takes it out.
    Text(String),
    Stars(u32),
}

/// Ones the strip shows of its own, from the folder's listing.
const SHOWN_ELSEWHERE: &[&str] = &[
    "System.ItemNameDisplay",
    "System.ItemTypeText",
    "System.Size",
    "System.DateModified",
    "System.DateCreated",
    "System.DateAccessed",
    "System.Image.Dimensions",
    "System.FileAttributes",
];

/// A string the shell allocated, without the invisible direction marks in its dates.
fn take(p: crate::Result<PWSTR>) -> String {
    let Ok(p) = p else {
        return String::new();
    };
    // SAFETY: CoTaskMemAlloc'd by the shell; read once and freed once.
    let s = unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    };
    s.chars()
        .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn wide(path: &Path) -> Vec<u16> {
    crate::wide(&path.to_string_lossy())
}

/// What Windows' details pane shows of the file, in its order, beyond its name, kind, size,
/// dates and dimensions. Empty for a kind it shows nothing more of; an error when the file
/// can't be read.
pub fn read(path: &Path) -> crate::Result<Vec<Detail>> {
    let attributes = crate::fileinfo::attributes(path).map_err(crate::fileinfo::error)?;
    let read_only = attributes & crate::fileinfo::READ_ONLY != 0;
    let w = wide(path);
    let mut out = Vec::new();
    // SAFETY: COM is initialized on this thread; a NUL-terminated path; interfaces are
    // released on drop, values cleared once, strings freed once by `take`.
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)?;
        let list: IPropertyDescriptionList =
            item.GetPropertyDescriptionList(&PKEY_PropList_PreviewDetails)?;
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_DEFAULT)?;
        // A handler without it can write everything it shows (the page above).
        let able = store.cast::<IPropertyStoreCapabilities>().ok();
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(d) = list.GetAt::<IPropertyDescription>(i) else {
                continue;
            };
            let name = take(d.GetCanonicalName());
            if name.is_empty() || SHOWN_ELSEWHERE.contains(&name.as_str()) {
                continue;
            }
            let mut key = PROPERTYKEY::default();
            if d.GetPropertyKey(&mut key).is_err() {
                continue;
            }
            let flags = d
                .GetTypeFlags(PDTF_ISINNATE | PDTF_MULTIPLEVALUES)
                .map(|f| f.0)
                .unwrap_or(PDTF_ISINNATE.0);
            let look = match d.GetDisplayType() {
                _ if name == "System.Rating" => Look::Stars,
                Ok(PDDT_STRING) if flags & PDTF_MULTIPLEVALUES.0 != 0 => Look::Several,
                Ok(PDDT_STRING) => Look::Text,
                Ok(PDDT_NUMBER) => Look::Number,
                Ok(PDDT_DATETIME) => Look::Date,
                _ => Look::Shown,
            };
            let writable = look != Look::Shown
                && !read_only
                && flags & PDTF_ISINNATE.0 == 0
                && able
                    .as_ref()
                    .is_none_or(|a| a.IsPropertyWritable(&key) != S_FALSE);
            let Ok(mut v) = store.GetValue(&key) else {
                continue;
            };
            let shown = take(PSFormatForDisplayAlloc(&key, &v, PDFF_DEFAULT));
            let text = match look {
                Look::Text | Look::Several | Look::Number if writable => {
                    take(PropVariantToStringAlloc(&v))
                }
                _ => shown.clone(),
            };
            let stars = match look {
                Look::Stars => PropVariantToUInt64(&v).unwrap_or(0).min(99) as u32,
                _ => 0,
            };
            let _ = PropVariantClear(&mut v);
            if shown.is_empty() && !writable {
                continue;
            }
            out.push(Detail {
                label: take(d.GetDisplayName()),
                invitation: take(d.GetEditInvitation()),
                name,
                shown,
                text,
                stars,
                look,
                writable,
            });
        }
    }
    Ok(out)
}

/// Writes the changes into the file through its handler. Refuses a read-only file; an error
/// when the file is in use (the handler can't open it), of a kind whose handler can't write
/// at all, or when a value isn't one (a date that isn't one).
pub fn write(path: &Path, changes: &[(String, Change)]) -> crate::Result<()> {
    let attributes = crate::fileinfo::attributes(path).map_err(crate::fileinfo::error)?;
    if attributes & crate::fileinfo::READ_ONLY != 0 {
        return Err(ERROR_FILE_READ_ONLY.to_hresult().into());
    }
    let w = wide(path);
    // SAFETY: COM is initialized on this thread; a NUL-terminated path; the store is
    // released on drop (without a commit nothing is written).
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_READWRITE) }?;
    for (name, change) in changes {
        let n = crate::wide(name);
        let mut key = PROPERTYKEY::default();
        // SAFETY: a NUL-terminated name; the key outlives the call.
        unsafe { PSGetPropertyKeyFromName(PCWSTR(n.as_ptr()), &mut key) }?;
        let mut v = value(&key, name, change)?;
        // SAFETY: a live store; the key and the value outlive their calls; the value is
        // cleared once.
        let set = unsafe {
            let set = match v.is_empty() {
                true => Ok(()),
                false => PSCoerceToCanonicalValue(&key, &mut v),
            }
            .and_then(|()| store.SetValue(&key, &v));
            let _ = PropVariantClear(&mut v);
            set
        };
        set?;
    }
    // SAFETY: a live store.
    unsafe { store.Commit() }
}

/// The value a change is to Windows.
fn value(key: &PROPERTYKEY, name: &str, change: &Change) -> crate::Result<PROPVARIANT> {
    let text = match change {
        Change::Stars(0) => return Ok(PROPVARIANT::default()),
        Change::Stars(n) => return Ok(PROPVARIANT::from((*n).min(99))),
        Change::Text(t) => t.trim(),
    };
    if text.is_empty() {
        return Ok(PROPVARIANT::default());
    }
    let mut raw = core::ptr::null_mut();
    // SAFETY: a key from `PSGetPropertyKeyFromName`; the out-pointer receives an interface of
    // the IID asked for, owned from then on by `d` (released on drop).
    let d: IPropertyDescription = unsafe {
        PSGetPropertyDescription(key, &IPropertyDescription::IID, &mut raw)?;
        IPropertyDescription::from_raw(raw)
    };
    // SAFETY: a live description.
    let (kind, flags) = unsafe {
        (
            d.GetDisplayType(),
            d.GetTypeFlags(PDTF_MULTIPLEVALUES).map(|f| f.0),
        )
    };
    if matches!(kind, Ok(PDDT_DATETIME)) {
        let t = local_date(text).ok_or_else(|| {
            crate::Error::new(
                E_FAIL,
                format!("\"{text}\" isn't a date that {name} can be."),
            )
        })?;
        // SAFETY: a FILETIME on the stack.
        return unsafe { InitPropVariantFromFileTime(&t) };
    }
    if flags.is_ok_and(|f| f & PDTF_MULTIPLEVALUES.0 != 0) {
        let joined = several(text);
        let w = crate::wide(&joined);
        // SAFETY: a NUL-terminated string.
        return unsafe { InitPropVariantFromStringAsVector(PCWSTR(w.as_ptr())) };
    }
    Ok(PROPVARIANT::from(text))
}

/// Several values as Windows splits them: apart by semicolons, without the spaces around
/// them, none empty, none twice. (Pure; unit tested.)
pub fn several(text: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        if !seen.iter().any(|s| s.eq_ignore_ascii_case(part)) {
            seen.push(part);
        }
    }
    seen.join(";")
}

/// A date and time typed as the user writes them (the region's way, as Windows shows them),
/// in UTC.
fn local_date(text: &str) -> Option<FILETIME> {
    const LOCALE_USER_DEFAULT: u32 = 0x400;
    let w = crate::wide(text);
    let mut local = SYSTEMTIME::default();
    let mut utc = SYSTEMTIME::default();
    let mut out = FILETIME::default();
    // SAFETY: a NUL-terminated string; the out-structures are on the stack and outlive their
    // calls.
    unsafe {
        let days = VarDateFromStr(PCWSTR(w.as_ptr()), LOCALE_USER_DEFAULT, 0).ok()?;
        if VariantTimeToSystemTime(days, &mut local) == 0 {
            return None;
        }
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut out).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_are_split_as_windows_splits_them() {
        assert_eq!(several(" a ; b;;c ; A"), "a;b;c");
        assert_eq!(several(""), "");
        assert_eq!(several("Ida; Ole 😀"), "Ida;Ole 😀");
    }

    /// A file of our own in the temp folder, gone when dropped.
    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new(name: &str, bytes: &[u8]) -> Self {
            let dir = std::env::temp_dir().join(format!("crow-details-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            Self(p)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = crate::fileinfo::set_attributes(&self.0, 0, crate::fileinfo::READ_ONLY);
            let _ = std::fs::remove_file(&self.0);
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }

    /// An MP3 with a title, before 2 s of silence.
    fn mp3() -> Vec<u8> {
        let mut t = vec![3u8];
        t.extend(b"Salt");
        let mut b = b"ID3\x03\0\0\0\0\0".to_vec();
        b.push(10 + t.len() as u8);
        b.extend(b"TIT2");
        b.extend((t.len() as u32).to_be_bytes());
        b.extend([0, 0]);
        b.extend(t);
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        b.extend(frame.repeat(80));
        b
    }

    fn find<'a>(all: &'a [Detail], name: &str) -> &'a Detail {
        all.iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("no {name} in {all:#?}"))
    }

    fn text(name: &str, t: &str) -> (String, Change) {
        (name.into(), Change::Text(t.into()))
    }

    #[test]
    fn a_songs_details_are_changed_and_read_back() {
        let _com = crate::com::init_sta();
        let f = Temp::new("song.mp3", &mp3());
        let all = read(&f.0).unwrap();
        eprintln!("{all:#?}");
        let title = find(&all, "System.Title");
        assert_eq!((title.text.as_str(), title.writable), ("Salt", true));
        let changes = [
            text("System.Title", "Sålt 😀"),
            text("System.Music.Artist", "Ida ; Ole"),
            text("System.Music.AlbumTitle", "Sea"),
            text("System.Media.Year", "2001"),
            text("System.Music.Genre", "Folk"),
            ("System.Rating".to_string(), Change::Stars(75)),
        ];
        write(&f.0, &changes).unwrap();
        let all = read(&f.0).unwrap();
        assert_eq!(find(&all, "System.Title").text, "Sålt 😀");
        assert_eq!(find(&all, "System.Music.Artist").text, "Ida; Ole");
        assert_eq!(find(&all, "System.Music.AlbumTitle").text, "Sea");
        assert_eq!(find(&all, "System.Media.Year").text, "2001");
        assert_eq!(find(&all, "System.Rating").stars, 75);
        // Taken out again.
        write(&f.0, &[text("System.Music.AlbumTitle", " ")]).unwrap();
        let all = read(&f.0).unwrap();
        assert_eq!(find(&all, "System.Music.AlbumTitle").text, "");
        // Still a song of 2 s.
        let t = crate::tags::read(&f.0).unwrap();
        assert!((1.0..3.0).contains(&t.seconds), "{t:?}");
    }

    #[test]
    fn a_file_in_use_or_read_only_is_not_written() {
        use std::os::windows::fs::OpenOptionsExt;
        let _com = crate::com::init_sta();
        let f = Temp::new("busy.mp3", &mp3());
        let before = std::fs::read(&f.0).unwrap();
        {
            let _open = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // others may read only
                .open(&f.0)
                .unwrap();
            let e = write(&f.0, &[text("System.Title", "x")]).unwrap_err();
            assert!(crate::copying::in_use(&e), "{e:?}");
        }
        crate::fileinfo::set_attributes(&f.0, crate::fileinfo::READ_ONLY, 0).unwrap();
        assert!(read(&f.0).unwrap().iter().all(|d| !d.writable));
        let e = write(&f.0, &[text("System.Title", "x")]).unwrap_err();
        assert_eq!(e.code(), ERROR_FILE_READ_ONLY.to_hresult());
        assert_eq!(std::fs::read(&f.0).unwrap(), before);
        assert!(read(Path::new(r"C:\none\none.mp3")).is_err());
    }

    #[test]
    fn a_photos_details_are_changed_and_read_back() {
        let _com = crate::com::init_sta();
        let Ok(bytes) = std::fs::read(r"C:\Windows\Web\Wallpaper\ThemeA\img20.jpg") else {
            return;
        };
        let f = Temp::new("photo.jpg", &bytes);
        let all = read(&f.0).unwrap();
        eprintln!("{all:#?}");
        let taken = find(&all, "System.Photo.DateTaken");
        assert!(taken.writable && taken.look == Look::Date, "{taken:?}");
        write(
            &f.0,
            &[
                text("System.Keywords", "sea; sun"),
                ("System.Rating".into(), Change::Stars(99)),
                text("System.Photo.DateTaken", "2001-02-03 04:05"),
            ],
        )
        .unwrap();
        let all = read(&f.0).unwrap();
        assert_eq!(find(&all, "System.Keywords").text, "sea; sun");
        assert_eq!(find(&all, "System.Rating").stars, 99);
        let shown = &find(&all, "System.Photo.DateTaken").shown;
        assert!(shown.contains("2001") && shown.contains("05"), "{shown}");
        let e = write(&f.0, &[text("System.Photo.DateTaken", "soon")]).unwrap_err();
        assert!(e.message().contains("isn't a date"), "{e:?}");
    }

    #[test]
    fn text_has_nothing_to_change() {
        let _com = crate::com::init_sta();
        let f = Temp::new("a.txt", b"hello");
        let all = read(&f.0).unwrap();
        eprintln!("{all:#?}");
        let f = Temp::new("a.docx", b"PK not really");
        eprintln!("{:#?}", read(&f.0));
    }
}
