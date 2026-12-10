//! Mouse pointers: the one for each purpose, the schemes they come in, and how they behave.
//!
//! - `HKCU\Control Panel\Cursors`: a file for each purpose; its default value is the scheme's
//!   name. `Schemes` below it are the user's, `HKLM\...\Control Panel\Cursors\Schemes`
//!   Windows' own: the files parted by commas, in the order of [`ROLES`].
//! - `SystemParametersInfoW` with `SPI_SETCURSORS` has Windows read them again:
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/menurc/about-cursors>

use windows::Win32::UI::WindowsAndMessaging::{
    HICON, IMAGE_CURSOR, LR_LOADFROMFILE, LoadImageW, SPI_GETCURSORSHADOW, SPI_GETMOUSESONAR,
    SPI_GETMOUSETRAILS, SPI_GETMOUSEVANISH, SPI_GETSNAPTODEFBUTTON, SPI_SETCURSORS,
    SPI_SETCURSORSHADOW, SPI_SETMOUSESONAR, SPI_SETMOUSETRAILS, SPI_SETMOUSEVANISH,
    SPI_SETSNAPTODEFBUTTON, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::PCWSTR;

use crate::icon::Icon;
use crate::registry::{self, Key, Kind, Root, Value};
use crate::soundscheme::{ensure, put};
use crate::sysparam;

/// What pointers are for: Windows' name, and people's, in the order schemes list them.
pub const ROLES: [(&str, &str); 17] = [
    ("Arrow", "Normal"),
    ("Help", "Help"),
    ("AppStarting", "Working in the background"),
    ("Wait", "Busy"),
    ("Crosshair", "Precision"),
    ("IBeam", "Text"),
    ("NWPen", "Handwriting"),
    ("No", "Not here"),
    ("SizeNS", "Taller or lower"),
    ("SizeWE", "Wider or narrower"),
    ("SizeNWSE", "Corner, to the left"),
    ("SizeNESW", "Corner, to the right"),
    ("SizeAll", "Move"),
    ("UpArrow", "Other"),
    ("Hand", "Link"),
    ("Pin", "Place"),
    ("Person", "Person"),
];

/// A file for each of [`ROLES`]; empty: Windows' plain one.
pub type Files = [String; 17];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub name: String,
    pub files: Files,
    /// The user's: it may be deleted.
    pub own: bool,
}

/// Where pointers are kept.
#[derive(Clone, Debug)]
pub struct Store(Key);

pub fn user() -> Store {
    Store(Key::new(Root::CurrentUser, r"Control Panel\Cursors"))
}

fn machine() -> Key {
    let path = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Control Panel\Cursors\Schemes";
    Key::new(Root::LocalMachine, path)
}

/// The files of a scheme as the registry has them in one text.
pub fn split(text: &str) -> Files {
    let mut parts = text.split(',');
    std::array::from_fn(|_| {
        let p = parts.next().unwrap_or_default().trim().trim_matches('"');
        match p.is_empty() {
            true => String::new(),
            false => crate::startup::expand_env(p),
        }
    })
}

fn listed(key: &Key, own: bool) -> Vec<Scheme> {
    registry::values(key)
        .unwrap_or_default()
        .into_iter()
        .filter(|v| !v.name.is_empty())
        .map(|v| Scheme {
            name: v.name.clone(),
            files: split(&v.text()),
            own,
        })
        .collect()
}

impl Store {
    fn schemes_key(&self) -> Key {
        self.0.child("Schemes")
    }

    /// The user's schemes, then Windows'.
    pub fn schemes(&self) -> Vec<Scheme> {
        let mut out = listed(&self.schemes_key(), true);
        out.extend(listed(&machine(), false));
        out
    }

    /// The scheme's name, if one was chosen, and the files used now.
    pub fn now(&self) -> (String, Files) {
        let get = |name: &str| {
            registry::value(&self.0, name)
                .ok()
                .flatten()
                .map(|v| crate::startup::expand_env(&v.text()))
                .unwrap_or_default()
        };
        (get(""), ROLES.map(|(id, _)| get(id)))
    }

    fn write(&self, name: &str, files: &Files, own: bool) -> crate::Result<()> {
        for ((id, _), f) in ROLES.iter().zip(files) {
            put(&self.0, id, f)?;
        }
        put(&self.0, "", name)?;
        // Whose the scheme is, as Windows' own page notes it: the user's or Windows'.
        if let Ok(v) = Value::parse("Scheme Source", Kind::Number, if own { "1" } else { "2" }) {
            registry::set(&self.0, &v)?;
        }
        Ok(())
    }

    /// Keeps a scheme under a name.
    pub fn save(&self, name: &str, files: &Files) -> crate::Result<()> {
        ensure(&self.schemes_key())?;
        // Windows parts the files by commas, and has no way to write one in a name.
        if let Ok(v) = Value::parse(name, Kind::Expand, &files.join(",")) {
            registry::set(&self.schemes_key(), &v)?;
        }
        Ok(())
    }

    pub fn delete(&self, name: &str) -> crate::Result<()> {
        registry::delete_value(&self.schemes_key(), name)
    }
}

/// Uses pointers from now on. `name` is the scheme's.
pub fn choose(name: &str, files: &Files, own: bool) -> crate::Result<()> {
    user().write(name, files, own)?;
    reload()
}

/// Uses another file for one purpose.
pub fn set(role: usize, file: &str) -> crate::Result<()> {
    if let Some((id, _)) = ROLES.get(role) {
        put(&user().0, id, file)?;
    }
    reload()
}

fn reload() -> crate::Result<()> {
    // SAFETY: the action has no parameters.
    unsafe { sysparam::set(SPI_SETCURSORS, 0, None) }
}

/// The picture of a pointer's file, `px` pixels in size.
pub fn load(file: &str, px: i32) -> Option<Icon> {
    let w = crate::wide(file);
    // SAFETY: a NUL-terminated path; the pointer that is made is taken over. Icons and
    // pointers are the same kind of thing to Windows, and deleted the same way.
    unsafe {
        let h = LoadImageW(
            None,
            PCWSTR(w.as_ptr()),
            IMAGE_CURSOR,
            px,
            px,
            LR_LOADFROMFILE,
        )
        .ok()?;
        Some(Icon::owned(HICON(h.0)))
    }
}

/// How pointers behave.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Habits {
    pub shadow: bool,
    /// How many pictures it leaves behind; 0: none.
    pub trail: u32,
    /// Ctrl shows where it is.
    pub find: bool,
    /// It hides while typing.
    pub vanish: bool,
    /// It goes to the button of a dialog by itself.
    pub snap: bool,
}

fn get(action: SYSTEM_PARAMETERS_INFO_ACTION) -> u32 {
    let mut v = 0u32;
    // SAFETY: the actions read here write one 32-bit value through pvParam.
    let r = unsafe {
        SystemParametersInfoW(
            action,
            0,
            Some((&mut v as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if r.is_ok() { v } else { 0 }
}

pub fn habits() -> Habits {
    Habits {
        shadow: get(SPI_GETCURSORSHADOW) != 0,
        trail: match get(SPI_GETMOUSETRAILS) {
            0 | 1 => 0,
            n => n,
        },
        find: get(SPI_GETMOUSESONAR) != 0,
        vanish: get(SPI_GETMOUSEVANISH) != 0,
        snap: get(SPI_GETSNAPTODEFBUTTON) != 0,
    }
}

/// Changes what is different from now.
pub fn set_habits(h: Habits) -> crate::Result<()> {
    let now = habits();
    // These take their value in place of the pointer.
    let flag = |action, was: bool, on: bool| {
        if was == on {
            return Ok(());
        }
        let v = usize::from(on) as *mut core::ffi::c_void;
        // SAFETY: the actions take a BOOL as pvParam itself.
        unsafe { sysparam::save(action, 0, Some(v)) }
    };
    flag(SPI_SETCURSORSHADOW, now.shadow, h.shadow)?;
    flag(SPI_SETMOUSESONAR, now.find, h.find)?;
    flag(SPI_SETMOUSEVANISH, now.vanish, h.vanish)?;
    if now.trail != h.trail {
        // SAFETY: the action takes its value in uiParam.
        unsafe { sysparam::save(SPI_SETMOUSETRAILS, h.trail, None)? };
    }
    if now.snap != h.snap {
        // SAFETY: as above.
        unsafe { sysparam::save(SPI_SETSNAPTODEFBUTTON, h.snap.into(), None)? };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soundscheme::TestKey;

    #[test]
    fn schemes_are_written_and_read() {
        let t = TestKey::new("Pointers");
        let s = Store(t.0.clone());
        let mut files: Files = Default::default();
        files[0] = r"C:\a b\arrow.cur".into();
        files[16] = r"C:\person.cur".into();
        s.write("Mine", &files, true).unwrap();
        assert_eq!(s.now(), ("Mine".into(), files.clone()));
        s.save("Mine", &files).unwrap();
        let own: Vec<Scheme> = s.schemes().into_iter().filter(|s| s.own).collect();
        assert_eq!(own.len(), 1);
        assert_eq!((own[0].name.as_str(), &own[0].files), ("Mine", &files));
        s.delete("Mine").unwrap();
        assert!(s.schemes().iter().all(|s| !s.own));
    }

    #[test]
    fn reads_windows_own() {
        let (_, files) = user().now();
        for s in user().schemes() {
            assert!(!s.name.is_empty());
        }
        if let Some(f) = files.iter().find(|f| f.to_lowercase().ends_with(".cur")) {
            assert!(load(f, 32).is_some(), "{f}");
        }
        assert!(load(r"C:\none.cur", 32).is_none());
        assert_eq!(habits(), habits());
    }
}
