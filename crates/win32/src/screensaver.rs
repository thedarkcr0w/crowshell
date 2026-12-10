//! The screen saver: which one, after how long, and whether coming back asks for the password.
//! Windows itself watches for nobody being there and starts it (no Explorer is needed).
//!
//! - `HKCU\Control Panel\Desktop`, `SCRNSAVE.EXE`: the program; none: no screen saver.
//! - `SystemParametersInfoW` with `SPI_SETSCREENSAVEACTIVE`, `SPI_SETSCREENSAVETIMEOUT` and
//!   `SPI_SETSCREENSAVESECURE`, kept in the user's profile:
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - What a screen saver is told (`/s`, `/p <window>`, `/c`):
//!   <https://learn.microsoft.com/en-us/windows/win32/lwef/screen-saver-library>

use std::path::Path;

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETSCREENSAVEACTIVE, SPI_GETSCREENSAVESECURE, SPI_GETSCREENSAVETIMEOUT,
    SPI_SETSCREENSAVEACTIVE, SPI_SETSCREENSAVESECURE, SPI_SETSCREENSAVETIMEOUT,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::registry::{self, Key, Kind, Root, Value};
use crate::sysparam;

const VALUE: &str = "SCRNSAVE.EXE";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The program, if one is chosen.
    pub file: Option<String>,
    /// Windows may start it.
    pub active: bool,
    /// After so many seconds.
    pub seconds: u32,
    /// Coming back asks for the password.
    pub secure: bool,
}

fn desktop() -> Key {
    Key::new(Root::CurrentUser, r"Control Panel\Desktop")
}

fn get(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut v = 0u32;
    // SAFETY: the three actions read here write one 32-bit value through pvParam.
    unsafe {
        SystemParametersInfoW(
            action,
            0,
            Some((&mut v as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()
    .map(|()| v)
}

pub fn read() -> State {
    let file = registry::value(&desktop(), VALUE)
        .ok()
        .flatten()
        .map(|v| v.text())
        .filter(|t| !t.is_empty());
    State {
        file,
        active: get(SPI_GETSCREENSAVEACTIVE).is_some_and(|v| v != 0),
        seconds: get(SPI_GETSCREENSAVETIMEOUT).unwrap_or(0),
        secure: get(SPI_GETSCREENSAVESECURE).is_some_and(|v| v != 0),
    }
}

/// Uses a screen saver, or none. Its path must not have spaces in it (Windows starts what
/// is written up to the first one): see [`short`].
pub fn choose(file: Option<&str>) -> crate::Result<()> {
    match file {
        Some(f) => {
            if let Ok(v) = Value::parse(VALUE, Kind::Text, f) {
                registry::set(&desktop(), &v)?;
            }
        }
        None if read().file.is_some() => registry::delete_value(&desktop(), VALUE)?,
        None => {}
    }
    // SAFETY: the action takes its value in uiParam.
    unsafe { sysparam::save(SPI_SETSCREENSAVEACTIVE, file.is_some().into(), None) }
}

/// Starts it after so many seconds (at least one minute).
pub fn set_seconds(seconds: u32) -> crate::Result<()> {
    // SAFETY: as above.
    unsafe { sysparam::save(SPI_SETSCREENSAVETIMEOUT, seconds.max(60), None) }
}

pub fn set_secure(on: bool) -> crate::Result<()> {
    // SAFETY: as above.
    unsafe { sysparam::save(SPI_SETSCREENSAVESECURE, on.into(), None) }
}

/// The path without spaces, if its drive keeps such names.
/// <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getshortpathnamew>
pub fn short(path: &Path) -> String {
    let long = path.to_string_lossy().into_owned();
    if !long.contains(' ') {
        return long;
    }
    let w = crate::wide(&long);
    let mut buf = [0u16; 1024];
    // SAFETY: a NUL-terminated path; the buffer's length travels with it.
    let n = unsafe {
        windows::Win32::Storage::FileSystem::GetShortPathNameW(
            windows::core::PCWSTR(w.as_ptr()),
            Some(&mut buf),
        )
    } as usize;
    match n {
        1..1024 => String::from_utf16_lossy(&buf[..n]),
        _ => long,
    }
}

/// Windows' own and other installed ones: name and file.
pub fn installed() -> Vec<(String, String)> {
    let dir = crate::startup::expand_env(r"%SystemRoot%\System32");
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut out: Vec<(String, String)> = files
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("scr")))
        .map(|p| {
            let stem = p.file_stem().unwrap_or_default().to_string_lossy();
            let name = match stem.to_lowercase().as_str() {
                "scrnsave" => "Blank".into(),
                "sstext3d" => "3D Text".into(),
                "photoscreensaver" => "Photos".into(),
                _ => stem.into_owned(),
            };
            (name, p.to_string_lossy().into_owned())
        })
        .collect();
    out.sort_by_cached_key(|(n, _)| n.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_without_changing() {
        let a = read();
        assert!(a.seconds < 1_000_000);
        assert_eq!(read(), a);
        for (name, file) in installed() {
            assert!(!name.is_empty() && file.to_lowercase().ends_with(".scr"));
        }
        assert_eq!(short(Path::new(r"C:\a\b.scr")), r"C:\a\b.scr");
    }
}
