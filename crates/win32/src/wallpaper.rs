//! The desktop wallpaper of a monitor, through `IDesktopWallpaper` (Microsoft Learn:
//! "IDesktopWallpaper interface"). Needs a COM apartment on the thread.
//!
//! Explorer implements that interface, so without Explorer it is not there. What it said last
//! is kept in `%LOCALAPPDATA%\CrowShell\wallpapers` for then; without that either, the copy
//! of the wallpaper Windows keeps in the user's Themes folder is used.

use std::sync::atomic::{AtomicU32, Ordering};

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
        Err(e) => {
            hear();
            remembered(monitor).or_else(copy).ok_or(e)
        }
    }
}

/// Before the line of what Windows was told the wallpaper is, when the others were written.
const TOLD: &str = "told|";

/// What any program told Windows last that the wallpaper is, as Windows keeps it. (What
/// `SPI_GETDESKWALLPAPER` says is another thing while Explorer runs: its own copy.)
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
/// (`SPI_SETDESKWALLPAPER`)
fn told() -> Option<String> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    crate::sysinfo::reg_string(HKEY_CURRENT_USER, r"Control Panel\Desktop", "WallPaper")
}

/// The same, when the others were written.
fn told_before(text: &str) -> Option<String> {
    let line = text.lines().find_map(|l| l.strip_prefix(TOLD));
    line.map(str::to_string)
}

/// Without Explorer: another program ("Set as desktop background" in a browser) may have told
/// Windows of another wallpaper since. It is for every display.
fn hear() {
    let (Some(now), Ok(text)) = (told(), kept()) else {
        return;
    };
    match told_before(&text) {
        Some(b) if b == now => {}
        Some(_) if std::path::Path::new(&now).is_file() => show_everywhere(now),
        // Not known yet, or nothing that can be shown: from now on.
        _ => write(&lines(&text)),
    }
}

/// Remembers a picture for every display, those nothing was remembered of yet as well.
fn show_everywhere(path: String) {
    let path = Some(path);
    let mut all = lines(&kept().unwrap_or_default());
    for (_, w) in &mut all {
        w.path.clone_from(&path);
    }
    for (m, _) in crate::monitor::all() {
        if !all.iter().any(|(r, _)| *r == m.monitor) {
            let w = Wallpaper {
                path: path.clone(),
                fit: Fit::Fill,
                background: (0, 0, 0),
            };
            all.push((m.monitor, w));
        }
    }
    write(&all);
}

/// What was known last about the wallpaper of that monitor, without asking Explorer, which
/// takes its time; it can be another one by now.
pub fn known(monitor: PxRect) -> Option<Wallpaper> {
    remembered(monitor).or_else(copy)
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

/// What is in there; nothing yet is no error.
fn kept() -> std::io::Result<String> {
    let file = memory().ok_or(std::io::ErrorKind::NotFound)?;
    match std::fs::read_to_string(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r,
    }
}

fn lines(text: &str) -> Vec<(PxRect, Wallpaper)> {
    text.lines().filter_map(Wallpaper::from_line).collect()
}

fn write(all: &[(PxRect, Wallpaper)]) {
    let mut text: String = all.iter().map(|(m, w)| w.to_line(*m) + "\n").collect();
    if let Some(now) = told() {
        text += &format!("{TOLD}{now}\n");
    }
    if let Some(f) = memory() {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Never half written: the dock and the desktop read it at the same time.
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let new = f.with_extension(format!("{}-{n}.tmp", std::process::id()));
        let done = std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, &f));
        if let Err(e) = done {
            let _ = std::fs::remove_file(&new);
            eprintln!("wallpaper not remembered: {e}");
        }
    }
}

fn remember(m: PxRect, w: &Wallpaper) {
    // What can't be read isn't to be written over.
    let Ok(text) = kept() else { return };
    let mut all = lines(&text);
    match all.iter_mut().find(|(r, _)| *r == m) {
        Some((_, old)) if old == w && told_before(&text) == told() => return,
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
    lines(&kept().unwrap_or_default())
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
    show_everywhere(path.to_string());
    // SAFETY: SPI_SETDESKWALLPAPER takes a NUL-terminated path that outlives the call.
    unsafe {
        crate::sysparam::save(
            windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER,
            0,
            Some(w.as_mut_ptr().cast()),
        )
    }
}

/// Asks Explorer, which has the wallpaper while it runs.
fn explorer<T>(f: impl FnOnce(&IDesktopWallpaper) -> windows::core::Result<T>) -> crate::Result<T> {
    // SAFETY: COM is initialized on this thread (documented); the interface goes on drop.
    let dw: IDesktopWallpaper = unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)? };
    f(&dw)
}

/// Changes what is remembered of every display that is there, and shows it: for without
/// Explorer.
fn change_each(change: impl Fn(PxRect, &mut Wallpaper)) {
    for (m, _) in crate::monitor::all() {
        let m = m.monitor;
        let mut w = remembered(m).or_else(copy).unwrap_or(Wallpaper {
            path: None,
            fit: Fit::Fill,
            background: (0, 0, 0),
        });
        change(m, &mut w);
        remember(m, &w);
    }
    crate::sysparam::announce(windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER);
}

/// Shows `path` on the display whose rectangle is `monitor`.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-idesktopwallpaper-setwallpaper>
pub fn set_on(monitor: PxRect, path: &str) -> crate::Result<()> {
    let file = crate::wide(path);
    let done = explorer(|dw| {
        // SAFETY: as for `ask`; the strings are NUL-terminated and outlive the calls.
        unsafe {
            for i in 0..dw.GetMonitorDevicePathCount()? {
                let id = crate::wide(&take(dw.GetMonitorDevicePathAt(i)?));
                let here = dw.GetMonitorRECT(PCWSTR(id.as_ptr()));
                if here.is_ok_and(|r| PxRect::from(r) == monitor) {
                    return dw.SetWallpaper(PCWSTR(id.as_ptr()), PCWSTR(file.as_ptr()));
                }
            }
        }
        Err(crate::Error::empty())
    });
    if done.is_err() {
        change_each(|m, w| {
            if m == monitor {
                w.path = Some(path.to_string());
            }
        });
    }
    Ok(())
}

impl Fit {
    pub const ALL: [(Fit, &'static str); 6] = [
        (Fit::Fill, "Fill"),
        (Fit::Fit, "Fit"),
        (Fit::Stretch, "Stretch"),
        (Fit::Tile, "Tile"),
        (Fit::Center, "Center"),
        (Fit::Span, "Span"),
    ];

    /// `WallpaperStyle` and `TileWallpaper` of `HKCU\Control Panel\Desktop`.
    /// <https://learn.microsoft.com/en-us/windows/win32/controls/themesfileformat-overview>
    fn style(self) -> (&'static str, &'static str) {
        match self {
            Fit::Center => ("0", "0"),
            Fit::Tile => ("0", "1"),
            Fit::Stretch => ("2", "0"),
            Fit::Fit => ("6", "0"),
            Fit::Fill => ("10", "0"),
            Fit::Span => ("22", "0"),
        }
    }
}

/// How pictures are placed, on every display.
pub fn set_fit(fit: Fit) -> crate::Result<()> {
    let position = match fit {
        Fit::Center => DWPOS_CENTER,
        Fit::Tile => DWPOS_TILE,
        Fit::Stretch => DWPOS_STRETCH,
        Fit::Fit => DWPOS_FIT,
        Fit::Fill => DWPOS_FILL,
        Fit::Span => DWPOS_SPAN,
    };
    // SAFETY: a plain method call.
    if explorer(|dw| unsafe { dw.SetPosition(position) }).is_ok() {
        return Ok(());
    }
    const DESKTOP: &str = r"Control Panel\Desktop";
    let (style, tile) = fit.style();
    crate::userreg::set_text(DESKTOP, "WallpaperStyle", style)?;
    crate::userreg::set_text(DESKTOP, "TileWallpaper", tile)?;
    change_each(|_, w| w.fit = fit);
    Ok(())
}

/// The color around and behind pictures.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setsyscolors>
pub fn set_background((r, g, b): (u8, u8, u8)) -> crate::Result<()> {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{COLOR_DESKTOP, SetSysColors};
    let color = COLORREF(u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
    // SAFETY: a plain method call.
    if explorer(|dw| unsafe { dw.SetBackgroundColor(color) }).is_ok() {
        return Ok(());
    }
    // SAFETY: one element each, as said.
    unsafe { SetSysColors(1, &COLOR_DESKTOP.0, &color)? };
    let text = format!("{r} {g} {b}");
    crate::userreg::set_text(r"Control Panel\Colors", "Background", &text)?;
    change_each(|_, w| w.background = (r, g, b));
    Ok(())
}

/// No picture: the color alone.
pub fn set_plain() -> crate::Result<()> {
    // SAFETY: a plain method call.
    if explorer(|dw| unsafe { dw.Enable(false) }).is_ok() {
        return Ok(());
    }
    crate::userreg::set_text(r"Control Panel\Desktop", "WallPaper", "")?;
    change_each(|_, w| w.path = None);
    Ok(())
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
        assert_eq!(Wallpaper::from_line(r"told|C:\a.jpg"), None);
    }

    #[test]
    fn what_windows_was_told_is_kept_beside_them() {
        let text = "0,0,1,1|Fill|0,0,0|C:\\b.jpg\ntold|C:\\a.jpg\n";
        assert_eq!(told_before(text).as_deref(), Some(r"C:\a.jpg"));
        assert_eq!((told_before(""), lines(text).len()), (None, 1));
    }
}
