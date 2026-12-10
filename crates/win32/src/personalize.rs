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

/// The shades Windows makes of an accent color, lightest first: three lighter ones, itself,
/// three darker ones. (Pure; unit tested.)
fn shades((r, g, b): (u8, u8, u8)) -> [(u8, u8, u8); 7] {
    let mix = |c: u8, to: f32, by: f32| (f32::from(c) + (to - f32::from(c)) * by).round() as u8;
    let all = |to: f32, by: f32| (mix(r, to, by), mix(g, to, by), mix(b, to, by));
    [
        all(255.0, 0.65),
        all(255.0, 0.4),
        all(255.0, 0.15),
        (r, g, b),
        all(0.0, 0.15),
        all(0.0, 0.4),
        all(0.0, 0.6),
    ]
}

/// Makes `c` the accent color of Windows and other programs: what its own page writes for
/// this user (it has no function for others; `uxtheme`'s is not documented). Programs that
/// look when they are told follow at once, the rest after the next sign-in.
pub fn set_windows_accent(c: (u8, u8, u8)) -> crate::Result<()> {
    const DWM: &str = r"Software\Microsoft\Windows\DWM";
    const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";
    let abgr = |(r, g, b): (u8, u8, u8)| u32::from_be_bytes([0xFF, b, g, r]);
    let argb = u32::from_be_bytes([0xC4, c.0, c.1, c.2]);
    let shades = shades(c);
    let mut palette: Vec<u8> = shades.iter().flat_map(|s| [s.0, s.1, s.2, 0]).collect();
    palette.extend([0xF7, 0x63, 0x0C, 0]); // the color of warnings, always the same
    crate::userreg::set_binary(HKEY_CURRENT_USER, ACCENT, "AccentPalette", &palette)?;
    crate::userreg::set_dword(ACCENT, "AccentColorMenu", abgr(c))?;
    crate::userreg::set_dword(ACCENT, "StartColorMenu", abgr(shades[5]))?;
    crate::userreg::set_dword(DWM, "AccentColor", abgr(c))?;
    crate::userreg::set_dword(DWM, "ColorizationColor", argb)?;
    crate::userreg::set_dword(DWM, "ColorizationAfterglow", argb)?;
    crate::sysparam::broadcast(w!("ImmersiveColorSet"));
    Ok(())
}

/// The accent color of Windows as it is set, (r, g, b).
pub fn windows_accent() -> Option<(u8, u8, u8)> {
    let n = reg_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\DWM",
        "AccentColor",
    )?;
    let [_, b, g, r] = n.to_be_bytes();
    Some((r, g, b))
}

/// A theme: a wallpaper and light or dark, by a name.
/// <https://learn.microsoft.com/en-us/windows/win32/controls/themesfileformat-overview>
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeFile {
    pub name: String,
    pub wallpaper: Option<String>,
    pub apps_light: Option<bool>,
    pub system_light: Option<bool>,
}

/// Reads what is used of a theme file (pure; unit tested).
fn parse_theme(text: &str) -> ThemeFile {
    let mut t = ThemeFile::default();
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(s) = line.strip_prefix('[') {
            section = s.trim_end_matches(']').to_ascii_lowercase();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        let light = || match v.to_ascii_lowercase().as_str() {
            "light" => Some(true),
            "dark" => Some(false),
            _ => None,
        };
        match (section.as_str(), k.as_str()) {
            ("theme", "displayname") => t.name = v.into(),
            (r"control panel\desktop", "wallpaper") if !v.is_empty() => {
                t.wallpaper = Some(crate::startup::expand_env(v));
            }
            ("visualstyles", "appmode") => t.apps_light = light(),
            ("visualstyles", "systemmode") => t.system_light = light(),
            _ => {}
        }
    }
    t
}

/// A name that is in a library: "@%SystemRoot%\System32\themeui.dll,-2060".
pub(crate) fn resolve_name(name: &str) -> Option<String> {
    if !name.starts_with('@') {
        return Some(name.to_string()).filter(|n| !n.is_empty());
    }
    let w = crate::wide(name);
    let mut buf = [0u16; 256];
    // SAFETY: a NUL-terminated string; the buffer's length travels with it.
    let r = unsafe {
        windows::Win32::UI::Shell::SHLoadIndirectString(
            windows::core::PCWSTR(w.as_ptr()),
            &mut buf,
            None,
        )
    };
    let n = buf.iter().position(|c| *c == 0)?;
    (r.is_ok() && n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
}

/// The themes of this PC and this user.
pub fn themes() -> Vec<ThemeFile> {
    let dirs = [
        crate::startup::expand_env(r"%SystemRoot%\Resources\Themes"),
        crate::startup::expand_env(r"%LOCALAPPDATA%\Microsoft\Windows\Themes"),
    ];
    let mut out: Vec<ThemeFile> = Vec::new();
    let files = dirs.iter().filter_map(|d| std::fs::read_dir(d).ok());
    for e in files.flatten().flatten() {
        let p = e.path();
        if !p
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("theme"))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        let text = match bytes.strip_prefix(&[0xFF, 0xFE]) {
            Some(b) => {
                let units: Vec<u16> = b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            None => String::from_utf8_lossy(&bytes).into_owned(),
        };
        let mut t = parse_theme(&text);
        let Some(name) = resolve_name(&t.name) else {
            continue;
        };
        t.name = name;
        if !out.iter().any(|o| o.name == t.name) {
            out.push(t);
        }
    }
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

/// Uses a theme: its wallpaper, and light or dark.
pub fn apply(t: &ThemeFile) -> crate::Result<()> {
    if let Some(l) = t.apps_light {
        set(Switch::AppsLight, l)?;
    }
    if let Some(l) = t.system_light {
        set(Switch::SystemLight, l)?;
    }
    match t
        .wallpaper
        .as_ref()
        .filter(|w| std::path::Path::new(w).is_file())
    {
        Some(w) => crate::wallpaper::set_all(w),
        None => Ok(()),
    }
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

/// The pictures in `folders` and the folders in them, by path; at most `max`.
pub fn pictures(folders: &[String], max: usize) -> Vec<String> {
    const EXTS: [&str; 5] = ["jpg", "jpeg", "png", "bmp", "webp"];
    let mut out = Vec::new();
    let mut dirs: Vec<(std::path::PathBuf, u32)> =
        folders.iter().rev().map(|f| (f.into(), 0)).collect();
    while let Some((dir, depth)) = dirs.pop() {
        let mut entries: Vec<_> = match std::fs::read_dir(&dir) {
            Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
            Err(_) => continue, // gone, or a drive that is not there now
        };
        entries.sort();
        let mut inside = Vec::new();
        for p in entries {
            if p.is_dir() {
                if depth < 3 {
                    inside.push((p, depth + 1));
                }
            } else if p
                .extension()
                .is_some_and(|x| EXTS.contains(&x.to_string_lossy().to_lowercase().as_str()))
            {
                out.push(p.to_string_lossy().into_owned());
                if out.len() >= max {
                    return out;
                }
            }
        }
        dirs.extend(inside.into_iter().rev());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_pictures_folder_by_folder() {
        let dir = std::env::temp_dir().join(format!("crow-pictures-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        for f in ["b.JPG", "a.png", "notes.txt", "in/c.webp"] {
            std::fs::write(dir.join(f), []).unwrap();
        }
        let folders = [dir.to_string_lossy().into_owned(), r"Q:\nowhere".into()];
        let names = |max| -> Vec<String> {
            pictures(&folders, max)
                .iter()
                .map(|p| p.rsplit('\\').next().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(9), ["a.png", "b.JPG", "c.webp"]);
        assert_eq!(names(1), ["a.png"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_theme_and_choices() {
        let t = theme();
        assert!(t.accent.is_some());
        let c = wallpaper_choices(None, 12);
        assert!(c.len() <= 12);
        println!("{:?}", themes());
    }

    #[test]
    fn shades_go_from_light_to_dark() {
        let s = shades((0, 120, 212));
        assert_eq!(s[3], (0, 120, 212));
        let light = |c: &(u8, u8, u8)| u32::from(c.0) + u32::from(c.1) + u32::from(c.2);
        assert!(s.windows(2).all(|w| light(&w[0]) > light(&w[1])));
    }

    #[test]
    fn reads_theme_files() {
        let t = parse_theme(
            "[Theme]\r\nDisplayName=Crow\r\n[Control Panel\\Desktop]\r\nWallpaper=C:\\a.jpg\r\n\
             [VisualStyles]\r\nSystemMode=Dark\r\nAppMode=Light\r\nPath=x\r\n",
        );
        assert_eq!(t.name, "Crow");
        assert_eq!(t.wallpaper.as_deref(), Some(r"C:\a.jpg"));
        assert_eq!((t.apps_light, t.system_light), (Some(true), Some(false)));
        assert_eq!(resolve_name("Crow").as_deref(), Some("Crow"));
    }
}
