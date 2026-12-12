//! Shortcuts (.lnk): what one opens and how, read and changed; and the pictures a program or
//! icon library offers for one. Needs a COM apartment.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ishelllinkw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ishelllinkdatalist>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-privateextracticonsw>

use std::path::Path;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    IShellLinkDataList, IShellLinkW, SLDF_RUNAS_USER, SLGP_RAWPATH, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HICON, PrivateExtractIconsW, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL,
};
use windows::core::{Interface, PCWSTR};

/// How a shortcut's program starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    Normal,
    Minimized,
    Maximized,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Shortcut {
    /// Empty when it opens something that is not a file (an app, a shell folder).
    pub target: String,
    pub args: String,
    /// The folder the program starts in.
    pub dir: String,
    pub comment: String,
    /// The file its picture is in, and which one; an empty file is the target's own.
    pub icon: (String, i32),
    pub show: Show,
    /// The key in the low byte, Shift 1, Ctrl 2 and Alt 4 in the high byte; 0 is none.
    pub hotkey: u16,
    /// Asks for administrator rights.
    pub admin: bool,
}

fn load(lnk: &Path) -> crate::Result<(IShellLinkW, IPersistFile)> {
    let w = crate::wide(&lnk.to_string_lossy());
    // SAFETY: COM is initialized on this thread; a NUL-terminated path that outlives the
    // call; interfaces are released on drop.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        file.Load(PCWSTR(w.as_ptr()), STGM_READ)?;
        Ok((link, file))
    }
}

/// The string one of the link's getters fills in.
fn text(get: impl FnOnce(&mut [u16]) -> crate::Result<()>) -> String {
    let mut buf = vec![0u16; 8192];
    if get(&mut buf).is_err() {
        return String::new();
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    String::from_utf16_lossy(&buf[..n])
}

pub fn read(lnk: &Path) -> crate::Result<Shortcut> {
    let (link, _) = load(lnk)?;
    let mut index = 0;
    // SAFETY: a live interface; every buffer is passed with its length and outlives its call.
    unsafe {
        let flags = link
            .cast::<IShellLinkDataList>()
            .and_then(|d| d.GetFlags())
            .unwrap_or(0);
        Ok(Shortcut {
            target: text(|b| link.GetPath(b, core::ptr::null_mut(), SLGP_RAWPATH.0 as u32)),
            args: text(|b| link.GetArguments(b)),
            dir: text(|b| link.GetWorkingDirectory(b)),
            comment: text(|b| link.GetDescription(b)),
            icon: (text(|b| link.GetIconLocation(b, &mut index)), index),
            show: match link.GetShowCmd() {
                Ok(SW_SHOWMAXIMIZED) => Show::Maximized,
                Ok(SW_SHOWMINNOACTIVE) => Show::Minimized,
                _ => Show::Normal,
            },
            hotkey: link.GetHotkey().unwrap_or(0),
            admin: flags & SLDF_RUNAS_USER.0 as u32 != 0,
        })
    }
}

/// What a shortcut that leads to no file opens, by the shell's name of it
/// ("::{3080F90D-D7AD-11D9-BD98-0000947B0257}", Show desktop); `None` for files.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-getidlist>
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-shgetnamefromidlist>
pub fn shell_object(lnk: &Path) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{ILFree, SHGetNameFromIDList, SIGDN_DESKTOPABSOLUTEPARSING};
    let (link, _) = load(lnk).ok()?;
    // SAFETY: a live interface; the item list it gives is ours, freed once with ILFree after
    // the name was read; the name is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let pidl = link.GetIDList().ok().filter(|p| !p.is_null())?;
        let name = SHGetNameFromIDList(pidl, SIGDN_DESKTOPABSOLUTEPARSING);
        ILFree(Some(pidl));
        let name = name.ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const core::ffi::c_void));
        text.filter(|t| t.starts_with("::"))
    }
}

/// The app (its application user model ID) whose windows a shortcut's are, where it says so:
/// those of web apps do.
pub fn app_id(lnk: &Path) -> Option<String> {
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    let (link, _) = load(lnk).ok()?;
    crate::appid::of_store(&link.cast::<IPropertyStore>().ok()?)
}

/// Changes what differs between `new` and what the shortcut says now.
pub fn write(lnk: &Path, new: &Shortcut) -> crate::Result<()> {
    let old = read(lnk)?;
    let (link, file) = load(lnk)?;
    let w = |s: &str| crate::wide(s);
    // SAFETY: a live interface; every string is NUL-terminated and outlives its call; a null
    // file name saves to the one it was loaded from.
    unsafe {
        if new.target != old.target {
            link.SetPath(PCWSTR(w(&new.target).as_ptr()))?;
        }
        if new.args != old.args {
            link.SetArguments(PCWSTR(w(&new.args).as_ptr()))?;
        }
        if new.dir != old.dir {
            link.SetWorkingDirectory(PCWSTR(w(&new.dir).as_ptr()))?;
        }
        if new.comment != old.comment {
            link.SetDescription(PCWSTR(w(&new.comment).as_ptr()))?;
        }
        if new.icon != old.icon {
            link.SetIconLocation(PCWSTR(w(&new.icon.0).as_ptr()), new.icon.1)?;
        }
        if new.show != old.show {
            link.SetShowCmd(match new.show {
                Show::Normal => SW_SHOWNORMAL,
                Show::Minimized => SW_SHOWMINNOACTIVE,
                Show::Maximized => SW_SHOWMAXIMIZED,
            })?;
        }
        if new.hotkey != old.hotkey {
            link.SetHotkey(new.hotkey)?;
        }
        if new.admin != old.admin {
            let list: IShellLinkDataList = link.cast()?;
            let flag = SLDF_RUNAS_USER.0 as u32;
            let flags = list.GetFlags()?;
            list.SetFlags(if new.admin {
                flags | flag
            } else {
                flags & !flag
            })?;
        }
        file.Save(PCWSTR(w(&lnk.to_string_lossy()).as_ptr()), true)
    }
}

/// Makes a shortcut.
pub fn create(lnk: &Path, what: &Shortcut) -> crate::Result<()> {
    let w = |s: &str| crate::wide(s);
    // SAFETY: as in `load` and `write`.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(w(&what.target).as_ptr()))?;
        if !what.args.is_empty() {
            link.SetArguments(PCWSTR(w(&what.args).as_ptr()))?;
        }
        if !what.dir.is_empty() {
            link.SetWorkingDirectory(PCWSTR(w(&what.dir).as_ptr()))?;
        }
        let file: IPersistFile = link.cast()?;
        file.Save(PCWSTR(w(&lnk.to_string_lossy()).as_ptr()), true)
    }
}

/// The pictures in a program, library or icon file, at most `max`, `px` pixels square.
pub fn icons_in(file: &str, px: u32, max: u32) -> Vec<crate::icon::Icon> {
    let file = crate::startup::expand_env(file);
    let mut name = [0u16; 260];
    let w = crate::wide(&file);
    if w.len() > name.len() {
        return Vec::new();
    }
    name[..w.len()].copy_from_slice(&w);
    let mut icons = vec![HICON::default(); max as usize];
    // SAFETY: the name is NUL-terminated in a buffer of MAX_PATH as the call asks; the icons
    // have room for as many as are asked for, and those returned are ours to destroy.
    let n =
        unsafe { PrivateExtractIconsW(&name, 0, px as i32, px as i32, Some(&mut icons), None, 0) };
    if n == u32::MAX {
        return Vec::new();
    }
    icons.truncate(n as usize);
    icons
        .into_iter()
        .filter(|h| !h.is_invalid())
        .map(crate::icon::Icon::owned)
        .collect()
}

const SHIFT: u8 = 1;
const CTRL: u8 = 2;
const ALT: u8 = 4;

/// "Ctrl + Alt + N" for a shortcut's key; empty for none. (Pure; unit tested.)
pub fn hotkey_text(key: u16) -> String {
    let (vk, with) = (key as u8, (key >> 8) as u8);
    let name = match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        _ => return String::new(),
    };
    let mut out = String::new();
    for (bit, word) in [(CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt")] {
        if with & bit != 0 {
            out.push_str(word);
            out.push_str(" + ");
        }
    }
    out + &name
}

/// The shortcut key for a key pressed with others held, as Windows takes it: a letter or digit
/// alone gets Ctrl and Alt. `None` for keys it can't be.
pub fn hotkey_of(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Option<u16> {
    let vk = vk as u8;
    let function = (0x70..=0x87).contains(&vk);
    let mut with = 0;
    for (on, bit) in [(ctrl, CTRL), (shift, SHIFT), (alt, ALT)] {
        if on {
            with |= bit;
        }
    }
    if !function && with.count_ones() < 2 {
        with = CTRL | ALT;
    }
    let key = u16::from(with) << 8 | u16::from(vk);
    (!hotkey_text(key).is_empty()).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_in_words() {
        assert_eq!(hotkey_text(0), "");
        assert_eq!(hotkey_text(0x0641 + 0x0D), "Ctrl + Alt + N");
        assert_eq!(hotkey_text(0x0070), "F1");
        assert_eq!(hotkey_of(0x4E, false, false, false), Some(0x064E));
        assert_eq!(hotkey_of(0x4E, true, true, false), Some(0x034E));
        assert_eq!(hotkey_of(0x11, true, false, false), None);
    }

    /// A shortcut made, read, changed and read again, in a temp folder.
    #[test]
    fn shortcuts_there_and_back() {
        let _com = crate::com::init_sta().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-lnk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lnk = dir.join("note.lnk");
        let made = Shortcut {
            target: r"C:\Windows\System32\notepad.exe".into(),
            args: "a.txt".into(),
            ..Default::default()
        };
        create(&lnk, &made).unwrap();
        let mut s = read(&lnk).unwrap();
        assert!(s.target.eq_ignore_ascii_case(&made.target));
        assert_eq!((s.args.as_str(), s.admin), ("a.txt", false));
        s.admin = true;
        s.show = Show::Maximized;
        s.comment = "Writes".into();
        s.hotkey = 0x064E;
        s.icon = (r"C:\Windows\System32\shell32.dll".into(), 3);
        write(&lnk, &s).unwrap();
        assert_eq!(read(&lnk).unwrap(), s);
        s.admin = false;
        write(&lnk, &s).unwrap();
        assert!(!read(&lnk).unwrap().admin);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn programs_have_pictures() {
        let icons = icons_in(r"%SystemRoot%\System32\shell32.dll", 32, 12);
        assert_eq!(icons.len(), 12);
        assert!(icons_in(r"C:\no such file.dll", 32, 4).is_empty());
    }
}
