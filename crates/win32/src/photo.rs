//! What a photo says about itself (when and how it was taken), in Windows' own words: the
//! shell property system's display text for each property, as in a file's Properties.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nf-propsys-shgetpropertystorefromparsingname>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nf-propsys-psformatfordisplayalloc>
//! - <https://learn.microsoft.com/en-us/windows/win32/properties/photo-bumper>

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, PDFF_DEFAULT, PSFormatForDisplayAlloc, PSGetPropertyKeyFromName,
    SHGetPropertyStoreFromParsingName,
};
use windows::core::PCWSTR;

/// Shown in this order; properties the photo does not have are left out.
const PROPERTIES: &[(&str, &str)] = &[
    ("Taken", "System.Photo.DateTaken"),
    ("Camera", "System.Photo.CameraModel"),
    ("Lens", "System.Photo.LensModel"),
    ("Aperture", "System.Photo.FNumber"),
    ("Exposure", "System.Photo.ExposureTime"),
    ("ISO", "System.Photo.ISOSpeed"),
    ("Focal length", "System.Photo.FocalLength"),
    ("Flash", "System.Photo.Flash"),
    ("Author", "System.Author"),
    ("Title", "System.Title"),
];

/// `(label, value)` pairs. Reads the file: call it on a worker thread with COM.
pub fn details(path: &std::path::Path) -> Vec<(&'static str, String)> {
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: NUL-terminated path; the store is released on drop.
    let store: IPropertyStore =
        match unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_DEFAULT) } {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
    PROPERTIES
        .iter()
        .filter_map(|&(label, name)| Some((label, value(&store, name)?)))
        .collect()
}

fn value(store: &IPropertyStore, name: &str) -> Option<String> {
    let name = crate::wide(name);
    let mut key = PROPERTYKEY::default();
    // SAFETY: NUL-terminated name; out-pointers outlive their calls; the value is cleared
    // once, and the display string (CoTaskMemAlloc'd) is read once and freed once.
    unsafe {
        PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key).ok()?;
        let mut v = store.GetValue(&key).ok()?;
        let text = PSFormatForDisplayAlloc(&key, &v, PDFF_DEFAULT);
        let _ = PropVariantClear(&mut v);
        let p = text.ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        // Dates carry invisible direction marks.
        let s: String = s?
            .chars()
            .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'))
            .collect();
        let s = s.trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}
