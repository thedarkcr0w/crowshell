//! The keyboards (layouts and input methods) of this user: which there are, adding, removing
//! and choosing the first one. `input.dll` has no import library, so its documented functions
//! are found by name.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/tsf/enumenabledlayoutortip>
//! - <https://learn.microsoft.com/en-us/windows/win32/tsf/installlayoutortip>
//! - <https://learn.microsoft.com/en-us/windows/win32/tsf/setdefaultlayoutortip>
//! - <https://learn.microsoft.com/en-us/windows/win32/tsf/layoutortipprofile>
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/windows-language-pack-default-values>

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Globalization::LCIDToLocaleName;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::core::{BOOL, GUID, PCSTR, PCWSTR, s, w};

use crate::sysinfo::reg_string;

/// A keyboard the user has, or may add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyboard {
    /// "0409:00000409": the language and the layout; or of an input method.
    pub id: String,
    /// "English (United States)".
    pub language: String,
    /// "US".
    pub name: String,
    /// The one new windows start with.
    pub default: bool,
}

/// `LAYOUTORTIPPROFILE`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Profile {
    kind: u32,
    langid: u16,
    clsid: GUID,
    profile: GUID,
    category: GUID,
    substitute: u32,
    flags: u32,
    id: [u16; 260],
}

const LOTP_KEYBOARDLAYOUT: u32 = 2;
const LOT_DEFAULT: u32 = 1;
const LOT_DISABLED: u32 = 2;
const ILOT_UNINSTALL: u32 = 1;

type Enum = unsafe extern "system" fn(PCWSTR, PCWSTR, PCWSTR, *mut Profile, u32) -> u32;
type Change = unsafe extern "system" fn(PCWSTR, u32) -> BOOL;

fn function(name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
    // SAFETY: a system library by its name, from System32 only; it stays loaded.
    unsafe {
        let lib = LoadLibraryExW(w!("input.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        GetProcAddress(lib, name)
    }
}

fn language(langid: u16) -> String {
    let mut buf = [0u16; 85];
    // SAFETY: the buffer's length travels with it.
    let n = unsafe { LCIDToLocaleName(langid as u32, Some(&mut buf), 0) };
    match n {
        0 => format!("{langid:04X}"),
        n => crate::region::language_name(&String::from_utf16_lossy(&buf[..n as usize - 1])),
    }
}

const LAYOUTS: &str = r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts";

fn layout_name(klid: &str) -> Option<String> {
    reg_string(
        HKEY_LOCAL_MACHINE,
        &format!(r"{LAYOUTS}\{klid}"),
        "Layout Text",
    )
}

/// The name of an input method, from where it is registered.
fn method_name(p: &Profile) -> Option<String> {
    let key = format!(
        r"SOFTWARE\Microsoft\CTF\TIP\{{{:?}}}\LanguageProfile\0x{:08x}\{{{:?}}}",
        p.clsid, p.langid, p.profile
    );
    reg_string(HKEY_LOCAL_MACHINE, &key, "Description")
}

/// The user's keyboards, the default first.
pub fn list() -> Vec<Keyboard> {
    let Some(f) = function(s!("EnumEnabledLayoutOrTip")) else {
        return Vec::new();
    };
    // SAFETY: the documented signature. With no array it tells how many there are; the array
    // has room for as many as passed.
    let profiles = unsafe {
        let f: Enum = core::mem::transmute(f);
        let null = PCWSTR::null();
        let n = f(null, null, null, core::ptr::null_mut(), 0);
        let mut v = vec![core::mem::zeroed::<Profile>(); n as usize];
        let n = f(null, null, null, v.as_mut_ptr(), n);
        v.truncate(n as usize);
        v
    };
    let mut out: Vec<Keyboard> = profiles
        .iter()
        .filter(|p| p.flags & LOT_DISABLED == 0)
        .map(|p| {
            let end = p.id.iter().position(|c| *c == 0).unwrap_or(p.id.len());
            let id = String::from_utf16_lossy(&p.id[..end]);
            let name = match p.kind {
                LOTP_KEYBOARDLAYOUT => id.split_once(':').and_then(|(_, k)| layout_name(k)),
                _ => method_name(p),
            };
            Keyboard {
                name: name.unwrap_or_else(|| "Input method".into()),
                language: language(p.langid),
                default: p.flags & LOT_DEFAULT != 0,
                id,
            }
        })
        .collect();
    out.sort_by_key(|k| !k.default);
    out
}

/// Every layout Windows has, by name.
pub fn available() -> Vec<Keyboard> {
    let mut v: Vec<Keyboard> = crate::installed::subkeys(HKEY_LOCAL_MACHINE, LAYOUTS)
        .into_iter()
        .filter(|k| k.len() == 8)
        .filter_map(|klid| {
            // The low half of a layout's number is its language.
            let langid = u32::from_str_radix(&klid, 16).ok()? as u16;
            Some(Keyboard {
                id: format!("{langid:04x}:{klid}"),
                language: language(langid),
                name: layout_name(&klid)?,
                default: false,
            })
        })
        .collect();
    v.sort_by_key(|k| (k.language.to_lowercase(), k.name.to_lowercase()));
    v
}

fn change(function_name: PCSTR, id: &str, flags: u32) -> crate::Result<()> {
    let failed = |m: &str| crate::Error::new(E_FAIL, m);
    let f = function(function_name).ok_or_else(|| failed("Windows has no such function"))?;
    let w = crate::wide(id);
    // SAFETY: the documented signature: a NUL-terminated string and flags.
    let ok = unsafe {
        let f: Change = core::mem::transmute(f);
        f(PCWSTR(w.as_ptr()), flags)
    };
    match ok.as_bool() {
        true => Ok(()),
        false => Err(failed("Windows refused it")),
    }
}

/// Adds a keyboard for this user.
pub fn add(id: &str) -> crate::Result<()> {
    change(s!("InstallLayoutOrTip"), id, 0)
}

pub fn remove(id: &str) -> crate::Result<()> {
    change(s!("InstallLayoutOrTip"), id, ILOT_UNINSTALL)
}

/// Makes it the one new windows start with.
pub fn set_default(id: &str) -> crate::Result<()> {
    change(s!("SetDefaultLayoutOrTip"), id, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads only.
    #[test]
    fn lists_keyboards() {
        let mine = list();
        assert!(!mine.is_empty());
        assert!(mine.iter().all(|k| !k.language.is_empty()), "{mine:?}");
        let all = available();
        assert!(all.len() > 100);
        assert!(all.iter().any(|k| k.id == "0409:00000409"));
        eprintln!("{mine:?}");
    }
}
