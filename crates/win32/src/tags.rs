//! What a song or film says about itself: title, artist, album and the like, through
//! Windows' property system, which knows the tags of all the kinds of files Windows plays.
//! <https://learn.microsoft.com/en-us/windows/win32/properties/music-bumper>

use std::path::Path;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt64,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_BESTEFFORT, IPropertyStore, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub genre: String,
    pub track: u32,
    /// Of a set of several.
    pub disc: u32,
    pub year: u32,
    pub seconds: f64,
}

/// Reads the file: worker threads with COM only.
pub fn read(path: &Path) -> Option<Tags> {
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path; the store is released on drop.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(w.as_ptr()), None, GPS_BESTEFFORT) }
            .ok()?;
    let text = |name: &str| value(&store, name, as_text).unwrap_or_default();
    let number = |name: &str| value(&store, name, as_number).unwrap_or(0);
    let first = |list: String| {
        list.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    // "1/2", of two.
    let set = text("System.Music.PartOfSet");
    Some(Tags {
        title: text("System.Title"),
        artist: text("System.Music.Artist"),
        album_artist: text("System.Music.AlbumArtist"),
        album: text("System.Music.AlbumTitle"),
        genre: first(text("System.Music.Genre")),
        track: number("System.Music.TrackNumber") as u32,
        disc: set
            .split('/')
            .next()
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0),
        year: number("System.Media.Year") as u32,
        seconds: number("System.Media.Duration") as f64 / 10_000_000.0,
    })
}

fn value<T>(
    store: &IPropertyStore,
    name: &str,
    f: impl FnOnce(&PROPVARIANT) -> Option<T>,
) -> Option<T> {
    let name = crate::wide(name);
    let mut key = PROPERTYKEY::default();
    // SAFETY: a NUL-terminated name; the out-pointer outlives its call; the value is
    // cleared once, after it was read.
    unsafe {
        PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key).ok()?;
        let mut v = store.GetValue(&key).ok()?;
        let out = f(&v);
        let _ = PropVariantClear(&mut v);
        out
    }
}

fn as_text(v: &PROPVARIANT) -> Option<String> {
    // SAFETY: a live value; the text (CoTaskMemAlloc'd) is read once and freed once.
    unsafe {
        let p = PropVariantToStringAlloc(v).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

fn as_number(v: &PROPVARIANT) -> Option<u64> {
    // SAFETY: a live value.
    unsafe { PropVariantToUInt64(v) }.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long_a_sound_is() {
        let _com = crate::com::init_sta();
        let f = Path::new(r"C:\Windows\Media\tada.wav");
        if f.is_file() {
            let t = read(f).unwrap();
            assert!((0.2..10.0).contains(&t.seconds), "{t:?}");
        }
        assert!(read(Path::new(r"C:\none.mp3")).is_none());
    }
}
