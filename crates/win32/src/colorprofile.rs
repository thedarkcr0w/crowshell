//! Color profiles: which ones a display has and which of them it uses, adding one from a file.
//! What Windows' Color Management window did.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofilegetdisplaylist>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofilegetdisplaydefault>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofileadddisplayassociation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofilesetdisplaydefaultassociation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofileremovedisplayassociation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-colorprofilegetdisplayuserscope>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-wcssetuseperuserprofiles>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-installcolorprofilew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/icm/nf-icm-enumcolorprofilesw>

use std::path::Path;

use windows::Win32::Foundation::{E_INVALIDARG, HLOCAL, LocalFree};
use windows::Win32::UI::ColorSystem::{
    COLORPROFILESUBTYPE, CPST_EXTENDED_DISPLAY_COLOR_MODE, CPST_STANDARD_DISPLAY_COLOR_MODE,
    CPT_ICC, ColorProfileAddDisplayAssociation, ColorProfileGetDisplayDefault,
    ColorProfileGetDisplayList, ColorProfileGetDisplayUserScope,
    ColorProfileRemoveDisplayAssociation, ColorProfileSetDisplayDefaultAssociation,
    ENUM_TYPE_VERSION, ENUMTYPEW, ET_DEVICECLASS, EnumColorProfilesW, InstallColorProfileW,
    WCS_PROFILE_MANAGEMENT_SCOPE, WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
    WcsSetUsePerUserProfiles,
};
use windows::core::{PCWSTR, PWSTR};

use crate::display::About;

/// `CLASS_MONITOR` (icm.h): "mntr".
const MONITOR: u32 = u32::from_be_bytes(*b"mntr");

/// The profiles of a display.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Profiles {
    /// File names.
    pub all: Vec<String>,
    /// The one that is used; `None`: sRGB, as if there were none.
    pub used: Option<String>,
}

/// A name for people: the file's, without its ending.
pub fn name(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(n, _)| n)
}

/// Takes the memory Windows gave.
fn free(p: *const core::ffi::c_void) {
    // SAFETY: the callers pass what the profile functions allocated with LocalAlloc, once.
    unsafe { LocalFree(Some(HLOCAL(p.cast_mut()))) };
}

fn scope(d: &About) -> WCS_PROFILE_MANAGEMENT_SCOPE {
    // SAFETY: plain values.
    unsafe { ColorProfileGetDisplayUserScope(d.adapter, d.source) }
        .unwrap_or(WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER)
}

fn mode(d: &About) -> COLORPROFILESUBTYPE {
    match d.hdr {
        true => CPST_EXTENDED_DISPLAY_COLOR_MODE,
        false => CPST_STANDARD_DISPLAY_COLOR_MODE,
    }
}

pub fn of(d: &About) -> Profiles {
    let scope = scope(d);
    let mut out = Profiles::default();
    let mut list: *mut PWSTR = core::ptr::null_mut();
    let mut n = 0u32;
    // SAFETY: out-pointers are locals; on success the list is `n` strings in one block, which
    // is freed once.
    unsafe {
        if ColorProfileGetDisplayList(scope, d.adapter, d.source, &mut list, &mut n).is_ok()
            && !list.is_null()
        {
            for i in 0..n as usize {
                if let Ok(s) = (*list.add(i)).to_string() {
                    out.all.push(s);
                }
            }
            free(list as *const _);
        }
        if let Ok(p) = ColorProfileGetDisplayDefault(scope, d.adapter, d.source, CPT_ICC, mode(d)) {
            out.used = p.to_string().ok().filter(|s| !s.is_empty());
            free(p.0 as *const _);
        }
    }
    out
}

/// The display profiles there are on this PC.
pub fn installed() -> Vec<String> {
    let want = ENUMTYPEW {
        dwSize: size_of::<ENUMTYPEW>() as u32,
        dwVersion: ENUM_TYPE_VERSION,
        dwFields: ET_DEVICECLASS,
        dwDeviceClass: MONITOR,
        ..Default::default()
    };
    let mut size = 0u32;
    // SAFETY: a size query, then a read into a buffer of that size.
    unsafe {
        let _ = EnumColorProfilesW(PCWSTR::null(), &want, None, &mut size, None);
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut n = 0u32;
        let ok = EnumColorProfilesW(
            PCWSTR::null(),
            &want,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            Some(&mut n),
        );
        if !ok.as_bool() {
            return Vec::new();
        }
        let mut all: Vec<String> = buf
            .split(|c| *c == 0)
            .take(n as usize)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            // Not the profiles of Windows' own color system, which no display has.
            .filter(|s| {
                let s = s.to_lowercase();
                s.ends_with(".icc") || s.ends_with(".icm")
            })
            .collect();
        all.sort_by_key(|s| s.to_lowercase());
        all.dedup();
        all
    }
}

/// Makes a display use one of the PC's profiles, for this user.
pub fn choose(d: &About, file: &str) -> crate::Result<()> {
    let has = of(d).all.iter().any(|f| f.eq_ignore_ascii_case(file));
    // This user's own list, instead of the one for everybody.
    let key = crate::display::device_key(&d.device);
    if let Some(key) = key {
        let key = crate::wide(&key);
        // SAFETY: a NUL-terminated name.
        let _ = unsafe { WcsSetUsePerUserProfiles(PCWSTR(key.as_ptr()), MONITOR, true) };
    }
    let w = crate::wide(file);
    let w = PCWSTR(w.as_ptr());
    let me = WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER;
    // SAFETY: a NUL-terminated name; plain values.
    unsafe {
        if !has || scope(d) != me {
            ColorProfileAddDisplayAssociation(me, w, d.adapter, d.source, true, d.hdr)?;
        }
        ColorProfileSetDisplayDefaultAssociation(me, w, CPT_ICC, mode(d), d.adapter, d.source)
    }
}

/// Takes a profile from a display; the file stays.
pub fn remove(d: &About, file: &str) -> crate::Result<()> {
    let w = crate::wide(file);
    // SAFETY: a NUL-terminated name; plain values.
    unsafe {
        ColorProfileRemoveDisplayAssociation(
            scope(d),
            PCWSTR(w.as_ptr()),
            d.adapter,
            d.source,
            d.hdr,
        )
    }
}

/// Adds a profile's file to the PC: its name there.
pub fn install(path: &Path) -> crate::Result<String> {
    let name = path
        .file_name()
        .ok_or_else(|| crate::Error::from(E_INVALIDARG))?;
    let w = crate::wide(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path.
    unsafe { InstallColorProfileW(PCWSTR::null(), PCWSTR(w.as_ptr())) }.ok()?;
    Ok(name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads.
    #[test]
    fn lists_profiles() {
        assert_eq!(
            name("sRGB Color Space Profile.icm"),
            "sRGB Color Space Profile"
        );
        assert_eq!(MONITOR, 0x6D6E_7472);
        eprintln!("{:?}", installed());
        for d in crate::display::about() {
            eprintln!("{d:?}: {:?}", of(&d));
        }
    }
}
