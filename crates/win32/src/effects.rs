//! Windows' visual effects: the check boxes of its "Performance Options".
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-animationinfo>
//!
//! Five more are only Explorer's: values it reads when it starts.
//!
//! Also how long the pointer rests on a menu item before its submenu opens (XP's Tweak UI had
//! it as "Menu speed"): `SPI_GETMENUSHOWDELAY`, `SPI_SETMENUSHOWDELAY`.

use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, SPI_GETANIMATION, SPI_GETCLIENTAREAANIMATION, SPI_GETCOMBOBOXANIMATION,
    SPI_GETCURSORSHADOW, SPI_GETDRAGFULLWINDOWS, SPI_GETDROPSHADOW, SPI_GETFONTSMOOTHING,
    SPI_GETLISTBOXSMOOTHSCROLLING, SPI_GETMENUANIMATION, SPI_GETMENUSHOWDELAY,
    SPI_GETSELECTIONFADE, SPI_GETTOOLTIPANIMATION, SPI_SETANIMATION, SPI_SETCLIENTAREAANIMATION,
    SPI_SETCOMBOBOXANIMATION, SPI_SETCURSORSHADOW, SPI_SETDRAGFULLWINDOWS, SPI_SETDROPSHADOW,
    SPI_SETFONTSMOOTHING, SPI_SETLISTBOXSMOOTHSCROLLING, SPI_SETMENUANIMATION,
    SPI_SETMENUSHOWDELAY, SPI_SETSELECTIONFADE, SPI_SETTOOLTIPANIMATION,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    Controls,
    Windows,
    Menus,
    Tooltips,
    FadeMenus,
    Combos,
    Lists,
    PointerShadow,
    WindowShadows,
    DragContents,
    SmoothFonts,
    /// Pictures of files instead of icons.
    Thumbnails,
    SelectionRectangle,
    LabelShadows,
    TaskbarAnimations,
    KeepPreviews,
}

/// Where an effect is kept.
enum At {
    /// Read through a pointer, and set through the pointer itself.
    Pointer(SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_ACTION),
    /// Set by the parameter beside it.
    Param(SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_ACTION),
    Animation,
    /// A value of the user's, what it is when on, and whether it is on when not there.
    Value(&'static str, &'static str, bool, bool),
}

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const DWM: &str = r"Software\Microsoft\Windows\DWM";
const NONE: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

impl Effect {
    pub const ALL: [Effect; 16] = [
        Effect::Windows,
        Effect::Controls,
        Effect::Menus,
        Effect::FadeMenus,
        Effect::Tooltips,
        Effect::Combos,
        Effect::Lists,
        Effect::WindowShadows,
        Effect::PointerShadow,
        Effect::DragContents,
        Effect::SmoothFonts,
        Effect::Thumbnails,
        Effect::SelectionRectangle,
        Effect::LabelShadows,
        Effect::TaskbarAnimations,
        Effect::KeepPreviews,
    ];

    /// Only Explorer's windows have it.
    pub fn explorer(self) -> bool {
        matches!(self.at(), At::Value(..))
    }

    pub fn title(self) -> &'static str {
        match self {
            Effect::Controls => "Animate buttons and lists",
            Effect::Windows => "Animate windows",
            Effect::Menus => "Fade or slide menus into view",
            Effect::Tooltips => "Fade or slide tooltips into view",
            Effect::FadeMenus => "Fade menu items out after a click",
            Effect::Combos => "Slide drop-down lists open",
            Effect::Lists => "Scroll lists smoothly",
            Effect::PointerShadow => "Shadow under the mouse pointer",
            Effect::WindowShadows => "Shadows under windows",
            Effect::DragContents => "Show a window's contents while it is dragged",
            Effect::SmoothFonts => "Smooth edges of letters",
            Effect::Thumbnails => "Thumbnails instead of icons",
            Effect::SelectionRectangle => "See-through selection rectangle",
            Effect::LabelShadows => "Shadows under the names of desktop icons",
            Effect::TaskbarAnimations => "Animations in the taskbar",
            Effect::KeepPreviews => "Keep the taskbar's previews",
        }
    }

    /// Windows has it on by itself.
    pub fn usual(self) -> bool {
        self != Effect::KeepPreviews
    }

    fn at(self) -> At {
        use At::*;
        match self {
            Effect::Controls => Pointer(SPI_GETCLIENTAREAANIMATION, SPI_SETCLIENTAREAANIMATION),
            Effect::Windows => Animation,
            Effect::Menus => Pointer(SPI_GETMENUANIMATION, SPI_SETMENUANIMATION),
            Effect::Tooltips => Pointer(SPI_GETTOOLTIPANIMATION, SPI_SETTOOLTIPANIMATION),
            Effect::FadeMenus => Pointer(SPI_GETSELECTIONFADE, SPI_SETSELECTIONFADE),
            Effect::Combos => Pointer(SPI_GETCOMBOBOXANIMATION, SPI_SETCOMBOBOXANIMATION),
            Effect::Lists => Pointer(SPI_GETLISTBOXSMOOTHSCROLLING, SPI_SETLISTBOXSMOOTHSCROLLING),
            Effect::PointerShadow => Pointer(SPI_GETCURSORSHADOW, SPI_SETCURSORSHADOW),
            Effect::WindowShadows => Pointer(SPI_GETDROPSHADOW, SPI_SETDROPSHADOW),
            Effect::DragContents => Param(SPI_GETDRAGFULLWINDOWS, SPI_SETDRAGFULLWINDOWS),
            Effect::SmoothFonts => Param(SPI_GETFONTSMOOTHING, SPI_SETFONTSMOOTHING),
            Effect::Thumbnails => Value(ADVANCED, "IconsOnly", false, true),
            Effect::SelectionRectangle => Value(ADVANCED, "ListviewAlphaSelect", true, true),
            Effect::LabelShadows => Value(ADVANCED, "ListviewShadow", true, true),
            Effect::TaskbarAnimations => Value(ADVANCED, "TaskbarAnimations", true, true),
            Effect::KeepPreviews => Value(DWM, "AlwaysHibernateThumbnails", true, false),
        }
    }

    /// `None`: Windows doesn't say.
    pub fn on(self) -> Option<bool> {
        match self.at() {
            At::Pointer(get, _) | At::Param(get, _) => {
                let mut v = 0u32;
                // SAFETY: these actions write one BOOL through pvParam.
                unsafe { SystemParametersInfoW(get, 0, Some((&raw mut v).cast()), NONE) }.ok()?;
                Some(v != 0)
            }
            At::Animation => {
                let mut a = animation(false);
                // SAFETY: the structure the action fills in, with its size in it.
                unsafe {
                    let p = Some((&raw mut a).cast());
                    SystemParametersInfoW(SPI_GETANIMATION, a.cbSize, p, NONE).ok()?;
                }
                Some(a.iMinAnimate != 0)
            }
            At::Value(sub, name, on, without) => {
                let v = crate::sysinfo::reg_dword(HKEY_CURRENT_USER, sub, name);
                Some(v.map_or(without, |v| (v != 0) == on))
            }
        }
    }

    pub fn set(self, to: bool) -> crate::Result<()> {
        match self.at() {
            // SAFETY: the value travels in the pointer; nothing is dereferenced.
            At::Pointer(_, set) => unsafe {
                crate::sysparam::save(set, 0, Some(to as usize as *mut core::ffi::c_void))
            },
            // SAFETY: no pointers are passed.
            At::Param(_, set) => unsafe { crate::sysparam::save(set, to as u32, None) },
            At::Animation => {
                let mut a = animation(to);
                // SAFETY: the structure the action reads, with its size in it.
                unsafe {
                    let p = Some((&raw mut a).cast());
                    crate::sysparam::save(SPI_SETANIMATION, a.cbSize, p)
                }
            }
            At::Value(sub, name, on, _) => crate::userreg::set_dword(sub, name, (to == on) as u32),
        }
    }
}

/// How long submenus wait before they open, in milliseconds; `None`: Windows doesn't say.
pub fn menu_delay() -> Option<u32> {
    let mut ms = 0u32;
    // SAFETY: the action writes one DWORD through pvParam.
    unsafe { SystemParametersInfoW(SPI_GETMENUSHOWDELAY, 0, Some((&raw mut ms).cast()), NONE) }
        .ok()?;
    Some(ms)
}

/// Sets it (at most 4 s), for this session and the ones after it.
pub fn set_menu_delay(ms: u32) -> crate::Result<()> {
    // SAFETY: the value travels in uiParam; no pointers are passed.
    unsafe { crate::sysparam::save(SPI_SETMENUSHOWDELAY, ms.min(4000), None) }
}

fn animation(on: bool) -> ANIMATIONINFO {
    ANIMATIONINFO {
        cbSize: size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: on as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_effect() {
        for e in Effect::ALL {
            assert!(e.on().is_some(), "{e:?}");
            assert!(!e.title().is_empty());
        }
        assert_eq!(Effect::ALL.iter().filter(|e| e.explorer()).count(), 5);
        assert!(menu_delay().is_some());
    }
}
