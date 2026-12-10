//! Network drives (shared folders of other PCs with a letter here), and the computers on the
//! network. Blocks: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetopenenumw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetenumresourcew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetaddconnection2w>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetcancelconnection2w>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid> (`FOLDERID_NetworkFolder`)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitem-bindtohandler>

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH, ERROR_DEVICE_ALREADY_REMEMBERED,
    ERROR_INVALID_PASSWORD, ERROR_LOGON_FAILURE, ERROR_MORE_DATA, ERROR_NO_NET_OR_BAD_PATH,
    ERROR_NOT_CONNECTED, ERROR_SESSION_CREDENTIAL_CONFLICT, ERROR_SUCCESS, HANDLE, WIN32_ERROR,
};
use windows::Win32::NetworkManagement::WNet::{
    CONNECT_TEMPORARY, CONNECT_UPDATE_PROFILE, NET_RESOURCE_SCOPE, NETRESOURCEW,
    RESOURCE_CONNECTED, RESOURCE_REMEMBERED, RESOURCETYPE_DISK, RESOURCEUSAGE_NONE,
    WNetAddConnection2W, WNetCancelConnection2W, WNetCloseEnum, WNetEnumResourceW, WNetGetUserW,
    WNetOpenEnumW,
};
use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_NetworkFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// "Z:", or empty for a folder without a letter.
    pub letter: String,
    /// "\\PC\Folder".
    pub folder: String,
    /// Who it is connected as.
    pub user: String,
    pub connected: bool,
    /// Connected again at every sign-in.
    pub kept: bool,
}

/// A computer on the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Computer {
    pub name: String,
    /// "\\PC".
    pub path: String,
}

/// # Safety
/// `p` is null or a NUL-terminated string.
unsafe fn text(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises.
    unsafe { p.to_string() }.unwrap_or_default()
}

/// The shared folders in a scope: letter and folder.
fn resources(scope: NET_RESOURCE_SCOPE) -> Vec<(String, String)> {
    let mut h = HANDLE::default();
    // SAFETY: an out-pointer to a local; the handle is closed below.
    let r = unsafe { WNetOpenEnumW(scope, RESOURCETYPE_DISK, RESOURCEUSAGE_NONE, None, &mut h) };
    if r != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut buf = vec![0u64; 2048]; // aligned for NETRESOURCEW
    loop {
        let mut n = u32::MAX;
        let mut size = size_of_val(&buf[..]) as u32;
        // SAFETY: a live handle; the buffer's size is passed with it.
        let r = unsafe { WNetEnumResourceW(h, &mut n, buf.as_mut_ptr().cast(), &mut size) };
        if r == ERROR_MORE_DATA && (size as usize) > size_of_val(&buf[..]) {
            buf.resize((size as usize).div_ceil(8), 0);
            continue;
        }
        if r != ERROR_SUCCESS {
            break; // no more, or the network is gone
        }
        // SAFETY: the buffer begins with `n` entries, whose strings are in it.
        unsafe {
            let all = core::slice::from_raw_parts(buf.as_ptr().cast::<NETRESOURCEW>(), n as usize);
            out.extend(
                all.iter()
                    .map(|r| (text(r.lpLocalName), text(r.lpRemoteName))),
            );
        }
    }
    // SAFETY: the handle opened above, closed once.
    let _ = unsafe { WNetCloseEnum(h) };
    out
}

fn user_of(name: &str) -> String {
    let w = crate::wide(name);
    let mut buf = [0u16; 256];
    let mut n = buf.len() as u32;
    // SAFETY: NUL-terminated name; the buffer and its length are passed together.
    let r = unsafe { WNetGetUserW(PCWSTR(w.as_ptr()), PWSTR(buf.as_mut_ptr()), &mut n) };
    match r {
        ERROR_SUCCESS => {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            String::from_utf16_lossy(&buf[..n])
        }
        _ => String::new(),
    }
}

/// The network drives.
pub fn list() -> Vec<Drive> {
    let kept = resources(RESOURCE_REMEMBERED);
    let mut v: Vec<Drive> = resources(RESOURCE_CONNECTED)
        .into_iter()
        .filter(|(_, f)| !f.to_uppercase().ends_with(r"\IPC$"))
        .map(|(letter, folder)| Drive {
            user: user_of(if letter.is_empty() { &folder } else { &letter }),
            kept: kept.iter().any(|k| !letter.is_empty() && k.0 == letter),
            connected: true,
            letter,
            folder,
        })
        .collect();
    for (letter, folder) in kept {
        if !v.iter().any(|d| d.letter == letter) {
            v.push(Drive {
                letter,
                folder,
                user: String::new(),
                connected: false,
                kept: true,
            });
        }
    }
    v.sort_by_key(|d| {
        (
            d.letter.is_empty(),
            d.letter.clone(),
            d.folder.to_lowercase(),
        )
    });
    v
}

/// Letters that are free, from the end of the alphabet, as Windows offers them.
pub fn free_letters() -> Vec<char> {
    // SAFETY: a plain call.
    let used = unsafe { GetLogicalDrives() };
    let kept = resources(RESOURCE_REMEMBERED);
    ('D'..='Z')
        .rev()
        .filter(|c| used & (1 << (*c as u32 - 'A' as u32)) == 0)
        .filter(|c| !kept.iter().any(|k| k.0.starts_with(*c)))
        .collect()
}

/// A typed folder as Windows wants it: "\\PC\Folder", also from "//pc/folder" and
/// "smb://pc/folder". `None` when it is something else.
pub fn parse_folder(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('"');
    let s = s.strip_prefix("smb:").unwrap_or(s).replace('/', "\\");
    let rest = s.strip_prefix(r"\\")?.trim_end_matches('\\');
    let mut parts = rest.split('\\');
    let good = |p: Option<&str>| p.is_some_and(|p| !p.is_empty());
    let fine = good(parts.next()) && good(parts.next()) && parts.all(|p| !p.is_empty());
    let odd = rest
        .chars()
        .any(|c| c.is_control() || "\"<>|*?".contains(c));
    (fine && !odd).then(|| format!(r"\\{rest}"))
}

fn check(r: WIN32_ERROR) -> crate::Result<()> {
    let said = match r {
        ERROR_SUCCESS => return Ok(()),
        ERROR_BAD_NETPATH | ERROR_NO_NET_OR_BAD_PATH => "That PC isn't found on the network",
        ERROR_BAD_NET_NAME => "That PC shares no folder of that name",
        ERROR_LOGON_FAILURE | ERROR_INVALID_PASSWORD => "The user name or password isn't right",
        ERROR_ACCESS_DENIED => "That PC doesn't let you in",
        ERROR_SESSION_CREDENTIAL_CONFLICT => {
            "That PC is connected as somebody else already: disconnect that first"
        }
        ERROR_DEVICE_ALREADY_REMEMBERED => "That letter is taken",
        r => return Err(r.to_hresult().into()),
    };
    Err(crate::Error::new(r.to_hresult(), said))
}

/// Connects a shared folder, with a letter ("Z:") or without. Without a user name Windows
/// takes the one signed in, or what it remembers. `keep`: again at every sign-in.
pub fn connect(
    letter: &str,
    folder: &str,
    user: &str,
    password: &str,
    keep: bool,
) -> crate::Result<()> {
    let (mut letter, mut folder) = (crate::wide(letter), crate::wide(folder));
    let (user_w, password_w) = (crate::wide(user), crate::wide(password));
    let r = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpLocalName: match letter.len() {
            1 => PWSTR::null(),
            _ => PWSTR(letter.as_mut_ptr()),
        },
        lpRemoteName: PWSTR(folder.as_mut_ptr()),
        ..Default::default()
    };
    let flags = match keep {
        true => CONNECT_UPDATE_PROFILE,
        false => CONNECT_TEMPORARY,
    };
    let given = |w: &Vec<u16>, s: &str| match s.is_empty() {
        true => PCWSTR::null(),
        false => PCWSTR(w.as_ptr()),
    };
    // SAFETY: NUL-terminated strings that outlive the call; nothing is asked on the screen.
    check(unsafe {
        WNetAddConnection2W(
            &r,
            given(&password_w, password),
            given(&user_w, user),
            flags,
        )
    })
}

/// The drives that are kept but not connected now.
pub fn offline() -> Vec<Drive> {
    let mut v = list();
    v.retain(|d| d.kept && !d.connected && !d.letter.is_empty());
    v
}

/// Who a kept drive was connected as, when it was not as who is signed in.
fn kept_user(letter: &str) -> String {
    use crate::registry::{Key, Root, value};
    let key = Key::new(Root::CurrentUser, &format!(r"Network\{}", &letter[..1]));
    let user = value(&key, "UserName").ok().flatten();
    user.map(|v| v.text())
        .filter(|u| u != "0")
        .unwrap_or_default()
}

/// Connects a kept drive again, with the password Windows remembers. It stays kept.
pub fn again(d: &Drive) -> crate::Result<()> {
    if !d.letter.is_ascii() || d.letter.is_empty() {
        return Ok(());
    }
    connect(&d.letter, &d.folder, &kept_user(&d.letter), "", false)
}

/// Connects all kept drives again, as Explorer does at sign-in: quietly, and once more a
/// little later for the ones whose PC isn't found yet (the network may still be coming).
/// Says which were connected, and which not.
pub fn all_again() -> Vec<(Drive, crate::Result<()>)> {
    const PAUSES: [u64; 4] = [0, 8, 20, 45];
    let mut done = Vec::new();
    let mut todo = offline();
    for (i, s) in PAUSES.iter().enumerate() {
        if todo.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(*s));
        for d in std::mem::take(&mut todo) {
            match again(&d) {
                Err(e) if i + 1 < PAUSES.len() && not_found(&e) => todo.push(d),
                r => done.push((d, r)),
            }
        }
    }
    done
}

/// The PC, or the network, isn't there (yet).
fn not_found(e: &crate::Error) -> bool {
    use windows::Win32::Foundation::{
        ERROR_NETWORK_UNREACHABLE, ERROR_NO_NETWORK, ERROR_UNEXP_NET_ERR,
    };
    [
        ERROR_BAD_NETPATH,
        ERROR_NO_NET_OR_BAD_PATH,
        ERROR_NETWORK_UNREACHABLE,
        ERROR_NO_NETWORK,
        ERROR_UNEXP_NET_ERR,
    ]
    .iter()
    .any(|w| e.code() == w.to_hresult())
}

/// Disconnects a drive (by its letter) or a folder; not connected again at sign-in. `force`:
/// also when files on it are open.
pub fn disconnect(name: &str, force: bool) -> crate::Result<()> {
    let w = crate::wide(name);
    // SAFETY: a NUL-terminated name.
    let r = unsafe { WNetCancelConnection2W(PCWSTR(w.as_ptr()), CONNECT_UPDATE_PROFILE, force) };
    match r {
        ERROR_NOT_CONNECTED => Ok(()),
        r => check(r),
    }
}

/// Looks for the computers on the network. Takes some seconds, and starts Windows' services
/// for it, so only when the user asks.
pub fn computers() -> Vec<Computer> {
    // The shell wants a thread of its own kind.
    let t = std::thread::spawn(|| {
        let _com = crate::com::init_sta().ok()?;
        let mut v: Vec<Computer> = Vec::new();
        // SAFETY: COM is initialized on this thread; interfaces are released on drop.
        unsafe {
            let net: IShellItem =
                SHGetKnownFolderItem(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None).ok()?;
            let items: IEnumShellItems = net.BindToHandler(None, &BHID_EnumItems).ok()?;
            loop {
                let mut one = [None];
                if items.Next(&mut one, None).is_err() {
                    break;
                }
                let Some(item) = one[0].take() else { break };
                let get = |k| crate::shell::display_name(&item, k);
                // Routers, media players and the like have other paths.
                let path = get(SIGDN_DESKTOPABSOLUTEPARSING).unwrap_or_default();
                let pc = path
                    .strip_prefix(r"\\")
                    .is_some_and(|p| !p.is_empty() && !p.contains('\\'));
                if pc {
                    let name = get(SIGDN_NORMALDISPLAY);
                    let name = name.unwrap_or_else(|| path[2..].to_string());
                    v.push(Computer { name, path });
                }
            }
        }
        v.sort_by_key(|c| c.name.to_lowercase());
        v.dedup();
        Some(v)
    });
    t.join().ok().flatten().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_read_as_people_type_them() {
        let is = |s: &str| parse_folder(s);
        assert_eq!(is(r"\\nas\music").as_deref(), Some(r"\\nas\music"));
        assert_eq!(is("//nas/music/ ").as_deref(), Some(r"\\nas\music"));
        assert_eq!(is("smb://nas/music/a").as_deref(), Some(r"\\nas\music\a"));
        for bad in [
            "",
            "nas",
            r"\\nas",
            r"\\nas\",
            r"C:\x",
            r"\\nas\\music",
            "\\\\n\\a\"b",
        ] {
            assert_eq!(is(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_what_is_not_found_is_tried_again() {
        assert!(not_found(&check(ERROR_BAD_NETPATH).unwrap_err()));
        assert!(!not_found(&check(ERROR_LOGON_FAILURE).unwrap_err()));
    }

    /// Reads only.
    #[test]
    fn reads_the_drives() {
        assert!(offline().iter().all(|d| d.kept && !d.connected));
        let _ = list();
        assert!(!free_letters().contains(&'C'));
    }
}
