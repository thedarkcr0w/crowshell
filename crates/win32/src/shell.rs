//! Installed apps, as the Start menu's "All apps" list shows them, and launching them.
//!
//! Apps come from the shell's Applications folder (`FOLDERID_AppsFolder`), which merges Start
//! menu shortcuts and packaged (Store) apps. Each item has a display name, a parsing name (an
//! app user model ID or a known-folder relative path), and an icon from
//! `IShellItemImageFactory`. Launching opens `shell:AppsFolder\<parsing name>` with
//! `ShellExecuteExW`, which is how the shell itself starts both kinds.
//!
//! Microsoft Learn: `SHGetKnownFolderItem`, `IShellItem::BindToHandler` (`BHID_EnumItems`),
//! `IShellItemImageFactory::GetImage`, `ShellExecuteExW`. Needs a COM apartment.

use windows::Win32::Foundation::{E_FAIL, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItemImageFactory,
    KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

/// Premultiplied BGRA pixels, top-down rows `width * 4` bytes apart.
#[derive(Clone, Debug, Default)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub name: String,
    /// Pass to [`open_app`].
    pub parsing: String,
    pub icon: Option<Bgra>,
}

pub(crate) fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: live item; the returned string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let p = item.GetDisplayName(kind).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

/// Enumerates installed apps, calling `each` per app as it is read (icons at `icon_px`).
/// Slow (shell and icon I/O): run it on a worker thread with its own COM apartment.
pub fn installed_apps(icon_px: u32, mut each: impl FnMut(AppEntry)) -> crate::Result<()> {
    // SAFETY: COM is initialized on this thread (documented requirement); every interface is
    // released on drop.
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else { break };
            let (Some(name), Some(parsing)) = (
                display_name(&item, SIGDN_NORMALDISPLAY),
                display_name(&item, SIGDN_PARENTRELATIVEPARSING),
            ) else {
                continue;
            };
            let icon = icon(&item, icon_px);
            each(AppEntry {
                name,
                parsing,
                icon,
            });
        }
    }
    Ok(())
}

fn icon(item: &IShellItem, px: u32) -> Option<Bgra> {
    use windows::core::Interface;
    // SAFETY: live item; the returned bitmap is ours and deleted after reading.
    unsafe {
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let size = SIZE {
            cx: px as i32,
            cy: px as i32,
        };
        let hbm = factory.GetImage(size, SIIGBF_ICONONLY).ok()?;
        take_bitmap(hbm)
    }
}

/// Reads a bitmap returned by the shell into premultiplied pixels and deletes it.
pub(crate) fn take_bitmap(hbm: HBITMAP) -> Option<Bgra> {
    let out = read_bitmap(hbm);
    // SAFETY: the caller owns `hbm` and hands it over; it is deleted exactly once.
    let _ = unsafe { DeleteObject(hbm.into()) };
    out
}

/// A menu item's bitmap, which stays the menu's. Values up to 11 are not bitmaps but ask for
/// system pictures or a callback.
pub(crate) fn copy_bitmap(hbm: HBITMAP) -> Option<Bgra> {
    let v = hbm.0 as isize;
    if v == -1 || (0..=11).contains(&v) {
        return None;
    }
    read_bitmap(hbm)
}

/// Copies a 32-bit bitmap's pixels, premultiplying them if they are straight alpha and making
/// bitmaps without any alpha opaque.
fn read_bitmap(hbm: HBITMAP) -> Option<Bgra> {
    let mut bm = BITMAP::default();
    // SAFETY: `bm` has room for a BITMAP; the handle is a live bitmap.
    let n = unsafe {
        GetObjectW(
            hbm.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast()),
        )
    };
    if n == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut data = vec![0u8; (w * h * 4) as usize];
    // SAFETY: a memory DC is created and deleted here; `data` holds `h` rows of `w * 4` bytes,
    // matching the 32-bit top-down format requested in `bmi`.
    let rows = unsafe {
        let dc = CreateCompatibleDC(None);
        let r = GetDIBits(
            dc,
            hbm,
            0,
            h,
            Some(data.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        r
    };
    if rows <= 0 {
        return None;
    }
    fix_alpha(&mut data);
    Some(Bgra {
        width: w,
        height: h,
        data,
    })
}

/// Normalizes shell bitmaps to premultiplied alpha.
fn fix_alpha(data: &mut [u8]) {
    let px = data.as_chunks_mut::<4>().0;
    if px.iter().all(|p| p[3] == 0) {
        px.iter_mut().for_each(|p| p[3] = 255);
        return;
    }
    let straight = px.iter().any(|p| p[0].max(p[1]).max(p[2]) > p[3]);
    if straight {
        for p in px {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

/// Starts an app by the parsing name from [`installed_apps`].
pub fn open_app(parsing: &str) -> crate::Result<()> {
    open(&format!("shell:AppsFolder\\{parsing}"))
}

/// Opens a file, folder, program or URI (such as `ms-settings:network-status`) the way the
/// shell would on a double-click. Without Explorer, folders open in CrowShell's Files.
pub fn open(target: &str) -> crate::Result<()> {
    run(target, "")
}

/// Runs `program` with `args` (a command line split by the caller), as the shell would; the
/// program may ask for elevation itself. Explorer is not started when it is not the shell
/// (see [`open`]).
pub fn run(program: &str, args: &str) -> crate::Result<()> {
    match instead_of_explorer(program, args) {
        Some(folder) => files(&folder),
        None => execute(w!("open"), program, args, QUIET),
    }
}

/// Runs `program` elevated: Windows shows its UAC prompt (`runas` verb), nothing is bypassed.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw>
pub fn run_as(program: &str, args: &str) -> crate::Result<()> {
    match instead_of_explorer(program, args) {
        Some(folder) => files(&folder),
        None => execute(w!("runas"), program, args, SEE_MASK_NOASYNC),
    }
}

/// Starts Explorer, which becomes the shell when there is no other desktop. Only for a user who
/// asked for Windows' desktop: [`open`] and [`run`] never start it as the shell.
pub fn start_explorer() -> crate::Result<()> {
    execute(w!("open"), "explorer.exe", "", QUIET)
}

const QUIET: u32 = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;

fn execute(verb: PCWSTR, program: &str, args: &str, mask: u32) -> crate::Result<()> {
    let program = crate::wide(program);
    let params = crate::wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: mask,
        lpVerb: verb,
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: if args.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(params.as_ptr())
        },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings outlive the call; no process handle is requested.
    unsafe { ShellExecuteExW(&mut info) }
}

/// Opens a folder (empty: the start page) in Files, which is next to every CrowShell app.
fn files(folder: &str) -> crate::Result<()> {
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("crowshell-files.exe"))
        .filter(|p| p.is_file())
        .ok_or_else(|| crate::Error::new(E_FAIL, "Explorer is not running and Files is missing"))?;
    execute(w!("open"), &exe.to_string_lossy(), &quoted(folder), QUIET)
}

/// `path` as one argument: a trailing backslash ("C:\") would escape the closing quote.
fn quoted(path: &str) -> String {
    match path {
        "" => String::new(),
        p if p.ends_with('\\') => format!("\"{p}\\\""),
        p => format!("\"{p}\""),
    }
}

/// The folder Files opens, when Windows would start Explorer for this and Explorer is not the
/// shell. Started then, it would bring back the desktop the user closed, or stay beside
/// CrowShell's.
fn instead_of_explorer(program: &str, args: &str) -> Option<String> {
    let resolve = |p: &str| {
        if p.to_ascii_lowercase().ends_with(".lnk") {
            let to = crate::files::link_target(std::path::Path::new(p))?;
            Some(to.to_string_lossy().into_owned())
        } else {
            folder_path(p)
        }
    };
    // Full paths only: a word is a program's name, whatever folders are around.
    let is_dir =
        |p: &str| std::path::Path::new(p).is_absolute() && std::path::Path::new(p).is_dir();
    let folder = explorers(program, args, &is_dir, &resolve)?;
    crate::taskbar::primary().is_none().then_some(folder)
}

/// Where a shell folder named like `shell:Downloads` or `::{...}` is, when it is on disk.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-shcreateitemfromparsingname>
fn folder_path(name: &str) -> Option<String> {
    use windows::Win32::UI::Shell::{SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
    let name = crate::wide(name);
    // SAFETY: COM is initialized on this thread, as ShellExecute asks too; the string is
    // NUL-terminated and outlives the call.
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }.ok()?;
    display_name(&item, SIGDN_FILESYSPATH)
}

/// Whether Windows would start Explorer for `program` and `args`, and the folder it would
/// show (empty: none in particular). `is_dir` asks the disk; `resolve` tells where a shortcut
/// points or a shell folder is. Pure otherwise; unit tested.
fn explorers(
    program: &str,
    args: &str,
    is_dir: &dyn Fn(&str) -> bool,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let t = program.trim().trim_matches('"');
    let lower = t.to_ascii_lowercase();
    let is_explorer = |p: &str| {
        let p = p.to_ascii_lowercase();
        let name = p.rsplit(['\\', '/']).next().unwrap_or("");
        name == "explorer.exe" || name == "explorer"
    };
    if let Some(app) = lower.strip_prefix(r"shell:appsfolder\") {
        return match app {
            "microsoft.windows.explorer" => Some(String::new()),
            // Windows Tools: a folder of shortcuts.
            "microsoft.windows.administrativetools" => {
                Some(resolve("shell:Common Administrative Tools").unwrap_or_default())
            }
            _ => is_explorer(app).then(String::new),
        };
    }
    if is_explorer(t) {
        return Some(explorer_folder(args, is_dir, resolve));
    }
    if lower.starts_with("shell:") || t.starts_with("::{") {
        return match lower.as_str() {
            "shell:mycomputerfolder" => Some(String::new()),
            "shell:recyclebinfolder" => Some("shell:RecycleBinFolder".into()),
            _ => resolve(t).filter(|p| is_dir(p)),
        };
    }
    if lower.starts_with("file:///") {
        let p = t[8..].replace('/', "\\").replace("%20", " ");
        return is_dir(&p).then_some(p);
    }
    if lower.ends_with(".lnk") {
        let to = resolve(t)?;
        return if is_dir(&to) {
            Some(to)
        } else {
            is_explorer(&to).then(String::new)
        };
    }
    is_dir(t).then(|| t.to_string())
}

/// The folder in Explorer's command line (`/select,"C:\a\b.txt"`, `/e,C:\`, `shell:Downloads`).
fn explorer_folder(
    args: &str,
    is_dir: &dyn Fn(&str) -> bool,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> String {
    let mut rest = args.trim();
    let mut select = false;
    while let Some(after) = rest.strip_prefix('/') {
        let end = after.find([',', ' ']).unwrap_or(after.len());
        select |= after[..end].eq_ignore_ascii_case("select");
        rest = after[end..].trim_start_matches([',', ' ']);
    }
    let p = rest.trim_matches('"');
    let dir = if select {
        std::path::Path::new(p).parent().and_then(|d| d.to_str())
    } else {
        Some(p)
    };
    match dir {
        Some(d) if is_dir(d) => d.to_string(),
        Some(d) if d.to_ascii_lowercase().starts_with("shell:") => {
            explorers(d, "", is_dir, resolve).unwrap_or_default()
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{explorers, fix_alpha, quoted};

    /// What would start Explorer, on a made-up disk.
    fn instead(program: &str, args: &str) -> Option<String> {
        let dir = |p: &str| matches!(p, r"C:\" | r"C:\Users" | r"D:\My Games" | r"C:\Downloads");
        explorers(program, args, &dir, &|p| match p {
            r"C:\games.lnk" => Some(r"D:\My Games".into()),
            r"C:\explore.lnk" => Some(r"C:\Windows\explorer.exe".into()),
            r"C:\app.lnk" => Some(r"C:\app.exe".into()),
            "shell:Downloads" => Some(r"C:\Downloads".into()),
            _ => None,
        })
    }

    #[test]
    fn what_would_start_explorer_opens_files() {
        for (program, args, folder) in [
            // Folders, however they are named.
            (r"C:\Users", "", r"C:\Users"),
            (r#""C:\Users""#, "", r"C:\Users"),
            ("file:///D:/My%20Games", "", r"D:\My Games"),
            ("shell:Downloads", "", r"C:\Downloads"),
            ("shell:RecycleBinFolder", "", "shell:RecycleBinFolder"),
            (r"C:\games.lnk", "", r"D:\My Games"),
            // Explorer itself.
            ("explorer", "", ""),
            (r"C:\Windows\EXPLORER.EXE", "", ""),
            (r"C:\explore.lnk", "", ""),
            (r"shell:AppsFolder\Microsoft.Windows.Explorer", "", ""),
            ("explorer.exe", r"C:\Users", r"C:\Users"),
            ("explorer.exe", r#"/e,"D:\My Games""#, r"D:\My Games"),
            ("explorer.exe", r#"/select,"C:\Users\a.txt""#, r"C:\Users"),
            ("explorer.exe", "shell:Downloads", r"C:\Downloads"),
            ("explorer.exe", r"C:\gone", ""),
        ] {
            assert_eq!(
                instead(program, args).as_deref(),
                Some(folder),
                "{program} {args}"
            );
        }
    }

    #[test]
    fn everything_else_goes_to_windows() {
        for (program, args) in [
            (r"C:\app.exe", ""),
            (r"C:\app.lnk", ""),
            (r"C:\gone.lnk", ""),
            (r"C:\Users\a.txt", ""),
            ("notepad", r"C:\Users"),
            ("ms-settings:display", ""),
            ("https://example.com", ""),
            (r"shell:AppsFolder\Some.App_x!App", ""),
        ] {
            assert_eq!(instead(program, args), None, "{program} {args}");
        }
    }

    #[test]
    fn folders_are_one_argument() {
        assert_eq!(quoted(r"C:\a b"), r#""C:\a b""#);
        assert_eq!(quoted(r"C:\"), r#""C:\\""#);
        assert_eq!(quoted(""), "");
    }

    /// Reads the real app list (machine dependent): `cargo test -p crow-win32 -- --ignored`.
    #[test]
    #[ignore]
    fn lists_installed_apps() {
        let _com = crate::com::init_sta().unwrap();
        let mut apps = Vec::new();
        let t = std::time::Instant::now();
        super::installed_apps(40, |a| apps.push(a)).unwrap();
        let with_icons = apps.iter().filter(|a| a.icon.is_some()).count();
        println!(
            "{} apps, {} with icons, {:?}",
            apps.len(),
            with_icons,
            t.elapsed()
        );
        for a in apps.iter().take(8) {
            println!("  {} <- {}", a.name, a.parsing);
        }
        assert!(!apps.is_empty());
    }

    #[test]
    fn opaque_bitmaps_without_alpha_become_opaque() {
        let mut d = vec![10, 20, 30, 0, 40, 50, 60, 0];
        fix_alpha(&mut d);
        assert_eq!(d, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn straight_alpha_is_premultiplied() {
        let mut d = vec![255, 255, 255, 128, 0, 0, 0, 0];
        fix_alpha(&mut d);
        assert_eq!(&d[..4], &[128, 128, 128, 128]);
    }

    #[test]
    fn premultiplied_alpha_is_kept() {
        let mut d = vec![100, 100, 100, 128, 0, 0, 0, 255];
        fix_alpha(&mut d);
        assert_eq!(d, vec![100, 100, 100, 128, 0, 0, 0, 255]);
    }
}
