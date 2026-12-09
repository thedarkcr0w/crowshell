//! Theme and wallpaper (Settings > Personalization): light or dark mode for apps and for
//! Windows, transparency effects, the accent color, and the wallpaper.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmgetcolorizationcolor>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regsetkeyvaluew>
//! - <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-settingchange>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-idesktopwallpaper-setwallpaper>
//!
//! Light/dark mode and transparency are the `HKCU\...\Themes\Personalize` values that Windows'
//! own Settings writes (`AppsUseLightTheme`, `SystemUsesLightTheme`, `EnableTransparency`); they
//! are not an API Microsoft documents, so a write is followed by the same `WM_SETTINGCHANGE`
//! ("ImmersiveColorSet") broadcast Settings sends, and nothing else is changed.

use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{PCWSTR, w};

use crate::sysinfo::reg_dword;

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    pub apps_light: bool,
    pub system_light: bool,
    pub transparency: bool,
    /// The accent (colorization) color, (r, g, b).
    pub accent: Option<(u8, u8, u8)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Switch {
    AppsLight,
    SystemLight,
    Transparency,
}

impl Switch {
    fn value(self) -> PCWSTR {
        match self {
            Switch::AppsLight => w!("AppsUseLightTheme"),
            Switch::SystemLight => w!("SystemUsesLightTheme"),
            Switch::Transparency => w!("EnableTransparency"),
        }
    }
}

pub fn theme() -> Theme {
    let get = |n: &str, default: bool| {
        reg_dword(HKEY_CURRENT_USER, PERSONALIZE, n).map_or(default, |v| v != 0)
    };
    let accent = {
        let (mut color, mut opaque) = (0u32, windows::core::BOOL(0));
        // SAFETY: out-pointers are locals.
        unsafe { windows::Win32::Graphics::Dwm::DwmGetColorizationColor(&mut color, &mut opaque) }
            .ok()
            .map(|()| ((color >> 16) as u8, (color >> 8) as u8, color as u8))
    };
    Theme {
        apps_light: get("AppsUseLightTheme", true),
        system_light: get("SystemUsesLightTheme", false),
        transparency: get("EnableTransparency", true),
        accent,
    }
}

/// Turns a switch on or off and tells running apps (as Windows' Settings does).
pub fn set(s: Switch, on: bool) -> crate::Result<()> {
    let sub = crate::wide(PERSONALIZE);
    let v: u32 = on as u32;
    // SAFETY: NUL-terminated key and value names; the data is one DWORD.
    let r = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            s.value(),
            REG_DWORD.0,
            Some((&v as *const u32).cast()),
            4,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(r.to_hresult().into());
    }
    // Windows that do not answer are waited for one after the other: not on this thread.
    let _ = std::thread::Builder::new()
        .name("theme-broadcast".into())
        .spawn(|| {
            let mut result = 0usize;
            // SAFETY: a broadcast with a static string; hung windows are skipped, the wait
            // for each is bounded.
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(w!("ImmersiveColorSet").as_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    500,
                    Some(&mut result),
                );
            }
        });
    Ok(())
}

/// Image files to offer as wallpapers: Windows' own wallpapers and the current wallpaper's
/// folder (at most `max`).
pub fn wallpaper_choices(current: Option<&str>, max: usize) -> Vec<String> {
    let exts = ["jpg", "jpeg", "png", "bmp", "webp"];
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(c) = current.and_then(|c| std::path::Path::new(c).parent()) {
        dirs.push(c.to_path_buf());
    }
    let web =
        std::path::PathBuf::from(std::env::var("windir").unwrap_or_else(|_| r"C:\Windows".into()))
            .join("Web")
            .join("Wallpaper");
    if let Ok(rd) = std::fs::read_dir(&web) {
        dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    }
    let mut out: Vec<String> = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let ok = p
                .extension()
                .is_some_and(|x| exts.contains(&x.to_string_lossy().to_lowercase().as_str()));
            let s = p.to_string_lossy().into_owned();
            if ok && !out.contains(&s) {
                out.push(s);
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_theme_and_choices() {
        let t = theme();
        assert!(t.accent.is_some());
        let c = wallpaper_choices(None, 12);
        assert!(c.len() <= 12);
    }
}
