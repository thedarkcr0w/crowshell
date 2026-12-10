//! The desktop wallpaper of a monitor, through `IDesktopWallpaper` (Microsoft Learn:
//! "IDesktopWallpaper interface"). Needs a COM apartment on the thread.
//!
//! Explorer implements that interface, so without Explorer it is not there. What it said last
//! is kept in `%LOCALAPPDATA%\CrowShell\wallpapers` for then; without that either, the copy
//! of the wallpaper Windows keeps in the user's Themes folder is used.

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH, DWPOS_TILE, DesktopWallpaper,
    IDesktopWallpaper,
};
use windows::core::{PCWSTR, PWSTR};

use crate::PxRect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fit {
    Center,
    Tile,
    Stretch,
    Fit,
    Fill,
    Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wallpaper {
    /// Image file, or `None` for a solid color background.
    pub path: Option<String>,
    pub fit: Fit,
    /// Background color (r, g, b), shown around a fitted or centered image.
    pub background: (u8, u8, u8),
}

/// Takes ownership of a COM-allocated string.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `p` is a NUL-terminated string allocated by the callee with CoTaskMemAlloc; it is
    // read once and freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

/// The wallpaper shown on the monitor whose rectangle is `monitor`.
pub fn for_monitor(monitor: PxRect) -> crate::Result<Wallpaper> {
    match ask(monitor) {
        Ok(w) => {
            remember(monitor, &w);
            Ok(w)
        }
        Err(e) => remembered(monitor).or_else(copy).ok_or(e),
    }
}

impl Wallpaper {
    /// "left,top,right,bottom|fit|r,g,b|path", as kept for when Explorer is not there.
    fn to_line(&self, m: PxRect) -> String {
        let (r, g, b) = self.background;
        format!(
            "{},{},{},{}|{:?}|{r},{g},{b}|{}",
            m.left,
            m.top,
            m.right,
            m.bottom,
            self.fit,
            self.path.as_deref().unwrap_or_default()
        )
    }

    fn from_line(line: &str) -> Option<(PxRect, Self)> {
        let mut parts = line.splitn(4, '|');
        let numbers =
            |s: &str| -> Option<Vec<i32>> { s.split(',').map(|n| n.trim().parse().ok()).collect() };
        let [left, top, right, bottom] = numbers(parts.next()?)?.try_into().ok()?;
        let fit = match parts.next()? {
            "Center" => Fit::Center,
            "Tile" => Fit::Tile,
            "Stretch" => Fit::Stretch,
            "Fit" => Fit::Fit,
            "Span" => Fit::Span,
            _ => Fit::Fill,
        };
        let [r, g, b] = numbers(parts.next()?)?.try_into().ok()?;
        let path = parts.next()?.trim();
        let m = PxRect {
            left,
            top,
            right,
            bottom,
        };
        let w = Wallpaper {
            path: (!path.is_empty()).then(|| path.to_string()),
            fit,
            background: (r as u8, g as u8, b as u8),
        };
        Some((m, w))
    }
}

fn memory() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("wallpapers"))
}

fn lines() -> Vec<(PxRect, Wallpaper)> {
    memory()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| t.lines().filter_map(Wallpaper::from_line).collect())
        .unwrap_or_default()
}

fn write(all: &[(PxRect, Wallpaper)]) {
    let text: String = all.iter().map(|(m, w)| w.to_line(*m) + "\n").collect();
    if let Some(f) = memory() {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&f, text) {
            eprintln!("wallpaper not remembered: {e}");
        }
    }
}

fn remember(m: PxRect, w: &Wallpaper) {
    let mut all = lines();
    match all.iter_mut().find(|(r, _)| *r == m) {
        Some((_, old)) if old == w => return,
        Some((_, old)) => *old = w.clone(),
        None => all.push((m, w.clone())),
    }
    write(&all);
}

fn remembered(m: PxRect) -> Option<Wallpaper> {
    let exists = |w: &Wallpaper| {
        w.path
            .as_ref()
            .is_none_or(|p| std::path::Path::new(p).is_file())
    };
    lines()
        .into_iter()
        .find(|(r, w)| *r == m && exists(w))
        .map(|(_, w)| w)
}

/// The copy of the wallpaper Windows keeps.
fn copy() -> Option<Wallpaper> {
    let f = std::path::PathBuf::from(std::env::var_os("APPDATA")?)
        .join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
    f.is_file().then(|| Wallpaper {
        path: Some(f.to_string_lossy().into_owned()),
        fit: Fit::Fill,
        background: (0, 0, 0),
    })
}

fn ask(monitor: PxRect) -> crate::Result<Wallpaper> {
    // SAFETY: COM must be initialized on this thread (documented); every interface is released
    // on drop and every returned string is freed by `take`.
    unsafe {
        let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        let mut path = String::new();
        for i in 0..dw.GetMonitorDevicePathCount()? {
            let id = take(dw.GetMonitorDevicePathAt(i)?);
            let wid = crate::wide(&id);
            if dw
                .GetMonitorRECT(PCWSTR(wid.as_ptr()))
                .is_ok_and(|r| PxRect::from(r) == monitor)
            {
                path = take(dw.GetWallpaper(PCWSTR(wid.as_ptr()))?);
                break;
            }
        }
        let fit = match dw.GetPosition()? {
            DWPOS_CENTER => Fit::Center,
            DWPOS_TILE => Fit::Tile,
            DWPOS_STRETCH => Fit::Stretch,
            DWPOS_FIT => Fit::Fit,
            DWPOS_SPAN => Fit::Span,
            DWPOS_FILL => Fit::Fill,
            _ => Fit::Fill,
        };
        let c = dw.GetBackgroundColor()?.0; // 0x00BBGGRR
        Ok(Wallpaper {
            path: (!path.is_empty()).then_some(path),
            fit,
            background: (c as u8, (c >> 8) as u8, (c >> 16) as u8),
        })
    }
}

/// Shows `path` on every monitor (`IDesktopWallpaper::SetWallpaper` with no monitor id, or,
/// without Explorer, as a system parameter).
pub fn set_all(path: &str) -> crate::Result<()> {
    let mut w = crate::wide(path);
    // SAFETY: COM is initialized on this thread; a null monitor id means all monitors.
    let done = unsafe {
        CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL)
            .and_then(|dw| dw.SetWallpaper(PCWSTR::null(), PCWSTR(w.as_ptr())))
    };
    if done.is_ok() {
        return Ok(());
    }
    let mut all = lines();
    for (_, w) in &mut all {
        w.path = Some(path.to_string());
    }
    write(&all);
    // SAFETY: SPI_SETDESKWALLPAPER takes a NUL-terminated path that outlives the call.
    unsafe {
        crate::sysparam::save(
            windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER,
            0,
            Some(w.as_mut_ptr().cast()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_a_wallpaper_as_a_line() {
        let m = PxRect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let w = Wallpaper {
            path: Some(r"C:\Pictures\a|b.jpg".into()),
            fit: Fit::Span,
            background: (1, 2, 3),
        };
        assert_eq!(Wallpaper::from_line(&w.to_line(m)), Some((m, w)));
        let none = Wallpaper {
            path: None,
            fit: Fit::Fill,
            background: (0, 0, 0),
        };
        assert_eq!(Wallpaper::from_line(&none.to_line(m)), Some((m, none)));
        assert_eq!(Wallpaper::from_line("nonsense"), None);
    }
}
