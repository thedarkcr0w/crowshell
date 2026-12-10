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

use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::core::w;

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
    fn value(self) -> &'static str {
        match self {
            Switch::AppsLight => "AppsUseLightTheme",
            Switch::SystemLight => "SystemUsesLightTheme",
            Switch::Transparency => "EnableTransparency",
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
    crate::userreg::set_dword(PERSONALIZE, s.value(), on as u32)?;
    crate::sysparam::broadcast(w!("ImmersiveColorSet"));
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
