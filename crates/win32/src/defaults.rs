//! Default apps: which app opens a file type or link protocol, and Windows' own chooser for
//! changing it.
//!
//! Reading is `AssocQueryStringW` (the friendly app name and its program). Changing a default
//! is only possible through Windows' own "How do you want to open" chooser
//! (`SHOpenWithDialog`), where the user picks and confirms, and which needs Explorer; CrowShell
//! never writes associations itself ([`crate::handlers`] has its own choices). The chooser is
//! modal, so call [`choose`] on a worker thread with a COM apartment.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-assocquerystringw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shopenwithdialog>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/ns-shlobj_core-openasinfo>

use windows::Win32::UI::Shell::{
    ASSOCF, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR,
    ASSOCSTR_APPID, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW,
    OAIF_ALLOW_REGISTRATION, OAIF_FORCE_REGISTRATION, OAIF_REGISTER_EXT, OAIF_URL_PROTOCOL,
    OPEN_AS_INFO_FLAGS, OPENASINFO, SHOpenWithDialog,
};
use windows::core::{PCWSTR, PWSTR};

fn query(kind: ASSOCSTR, assoc: &str) -> Option<String> {
    query_as(ASSOCF_INIT_IGNOREUNKNOWN | ASSOCF_NOTRUNCATE, kind, assoc)
}

fn query_as(how: ASSOCF, kind: ASSOCSTR, assoc: &str) -> Option<String> {
    let a = crate::wide(assoc);
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: NUL-terminated association; the buffer and its length in characters are passed
    // together and outlive the call.
    let hr = unsafe {
        AssocQueryStringW(
            how,
            kind,
            PCWSTR(a.as_ptr()),
            PCWSTR::null(),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if hr.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let s = String::from_utf16_lossy(&buf[..n]);
    (!s.is_empty()).then_some(s)
}

/// The program Windows opens `assoc` with, as it is registered.
pub(crate) fn program(assoc: &str) -> Option<String> {
    query(ASSOCSTR_EXECUTABLE, assoc)
}

/// The packaged app ("Name_id!App") that opens links of a scheme ("claude"), if one does.
pub(crate) fn store_app_of_links(scheme: &str) -> Option<String> {
    query_as(
        ASSOCF_INIT_IGNOREUNKNOWN | ASSOCF_NOTRUNCATE | ASSOCF_IS_PROTOCOL,
        ASSOCSTR_APPID,
        scheme,
    )
    .filter(|id| id.contains('!'))
}

/// The packaged app ("Name_id!App") that Windows opens files of a kind (".mp4") with, if one
/// does.
pub(crate) fn store_app_of_files(ext: &str) -> Option<String> {
    query(ASSOCSTR_APPID, ext).filter(|id| id.contains('!'))
}

/// The app that opens `assoc` (an extension such as ".pdf", or a protocol such as "http"):
/// its name, and its program when it has one on disk. `None` when nothing is set.
pub fn default_app(assoc: &str) -> Option<(String, Option<String>)> {
    let name = query(ASSOCSTR_FRIENDLYAPPNAME, assoc)?;
    let exe = query(ASSOCSTR_EXECUTABLE, assoc).filter(|p| std::path::Path::new(p).is_file());
    Some((name, exe))
}

/// Shows Windows' chooser for `assoc`, where the user can pick an app and make it the
/// default. Blocks until it closes: call it on a worker thread.
pub fn choose(owner: Option<crate::Hwnd>, assoc: &str) -> crate::Result<()> {
    let protocol = !assoc.starts_with('.');
    // For an extension the chooser takes a file name: any name with that extension.
    let file = if protocol {
        assoc.to_string()
    } else {
        format!("file{assoc}")
    };
    let f = crate::wide(&file);
    let flags = OAIF_ALLOW_REGISTRATION.0
        | OAIF_FORCE_REGISTRATION.0
        | if protocol {
            OAIF_URL_PROTOCOL.0
        } else {
            OAIF_REGISTER_EXT.0
        };
    let info = OPENASINFO {
        pcszFile: PCWSTR(f.as_ptr()),
        pcszClass: PCWSTR::null(),
        oaifInFlags: OPEN_AS_INFO_FLAGS(flags),
    };
    // SAFETY: `info` and the name it points to outlive the call; the dialog is Windows' own.
    unsafe { SHOpenWithDialog(owner.map(|h| h.raw()), &info) }
}

/// Shows Windows' "Open with" chooser for one file and opens it with the app picked (the
/// default changes only if the user ticks "Always"). Blocks until it closes: call it on a
/// worker thread.
pub fn open_with(owner: Option<crate::Hwnd>, file: &std::path::Path) -> crate::Result<()> {
    use windows::Win32::UI::Shell::OAIF_EXEC;
    let f = crate::wide(&file.to_string_lossy());
    let info = OPENASINFO {
        pcszFile: PCWSTR(f.as_ptr()),
        pcszClass: PCWSTR::null(),
        oaifInFlags: OPEN_AS_INFO_FLAGS(OAIF_ALLOW_REGISTRATION.0 | OAIF_EXEC.0),
    };
    // SAFETY: `info` and the path it points to outlive the call; the dialog is Windows' own.
    unsafe { SHOpenWithDialog(owner.map(|h| h.raw()), &info) }
}

#[cfg(test)]
mod tests {
    /// Reads this user's defaults (machine dependent, changes nothing, shows nothing).
    #[test]
    #[ignore]
    fn reads_defaults() {
        for a in [
            "http", "mailto", ".pdf", ".jpg", ".mp4", ".mp3", ".txt", ".zip",
        ] {
            println!("{a}: {:?}", super::default_app(a));
        }
    }
}
