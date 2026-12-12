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

use windows::Win32::Foundation::SIZE;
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
            if target_of(&item).is_some_and(|t| is_gone(&t)) {
                continue;
            }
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

/// The program an app of the Applications folder is a shortcut to.
/// <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-link-targetparsingpath>
fn target_of(item: &IShellItem) -> Option<String> {
    use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
    use windows::Win32::UI::Shell::IShellItem2;
    use windows::core::Interface;
    // SAFETY: live item; the returned string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let item: IShellItem2 = item.cast().ok()?;
        let p = item.GetString(&PKEY_Link_TargetParsingPath).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

/// Whether a program isn't there any more: Explorer keeps Windows' list of apps, and one that
/// was removed while it is off stays in it. Of drives here only, whose answer comes at once.
/// (Pure but for that question; unit tested.)
fn is_gone(target: &str) -> bool {
    let p = std::path::Path::new(target);
    let drive = target.get(1..3) == Some(":\\");
    drive && p.extension().is_some() && matches!(p.try_exists(), Ok(false))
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
        without_frame(take_bitmap(hbm)?, |px| icon(item, px))
    }
}

/// What an icon that has no large picture is at most.
const SMALL: u32 = 48;

/// Where somewhat more than [`SMALL`] pixels were asked for and the icon has no larger picture,
/// the shell puts the small one into a frame: then that, read by `icon`, without it.
pub(crate) fn without_frame(b: Bgra, icon: impl FnOnce(u32) -> Option<Bgra>) -> Option<Bgra> {
    let near = b.width > SMALL && b.width <= SMALL * 3 / 2;
    if near && is_framed(&b) {
        return icon(SMALL).or(Some(b));
    }
    Some(b)
}

/// Whether the outermost pixels are a thin gray line around nothing but the middle.
fn is_framed(b: &Bgra) -> bool {
    let (w, h) = (b.width as usize, b.height as usize);
    if w != h || w < 16 || b.data.len() != w * h * 4 {
        return false;
    }
    let at = |x: usize, y: usize| &b.data[(y * w + x) * 4..][..4];
    let line = |p: &[u8]| p[0] == p[1] && p[1] == p[2] && (16..128).contains(&p[3]);
    let edges = |i: usize, d: usize| [at(i, d), at(i, w - 1 - d), at(d, i), at(w - 1 - d, i)];
    (3..w - 3).all(|i| edges(i, 0).into_iter().all(line))
        && (3..w - 3).all(|i| edges(i, 2).into_iter().all(|p| p[3] == 0))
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
    let mut data = vec![0u8; w as usize * h as usize * 4];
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

pub use crate::explorerless::{DOCK_DOES, DockDoes};

/// Starts an app by the parsing name from [`installed_apps`].
pub fn open_app(parsing: &str) -> crate::Result<()> {
    open(&app_target(parsing))
}

/// What to open or run for an app's parsing name: shortcuts and links, which are known from
/// the Start menu's folders, as they are.
pub fn app_target(parsing: &str) -> String {
    let lower = parsing.to_ascii_lowercase();
    match lower.contains("://") || lower.contains(":\\") && lower.ends_with(".lnk") {
        true => parsing.to_string(),
        false => format!("shell:AppsFolder\\{parsing}"),
    }
}

/// Where a folder of Windows' is that is called "shell:startup" or "::{...}", when it is on a
/// disk. Needs a COM apartment.
pub fn folder(name: &str) -> Option<String> {
    crate::explorerless::folder_path(name)
}

/// Runs a program in a folder, as Explorer does what is typed into its path bar.
pub fn run_in(program: &str, args: &str, dir: &std::path::Path) -> crate::Result<()> {
    let dir = dir.to_string_lossy();
    let (program, args) = crate::explorerless::instead(program, args)?
        .unwrap_or_else(|| (program.to_string(), args.to_string()));
    execute_in(w!("open"), &program, &args, QUIET, Some(&dir))
}

/// Opens a file, folder, program or URI the way the shell would on a double-click. What is
/// Explorer's (folders, Windows' Settings) opens in CrowShell's apps, and what the user chose
/// a program for with that ([`crate::handlers`]).
pub fn open(target: &str) -> crate::Result<()> {
    run(target, "")
}

/// Whether a file opens in CrowShell's Files when it is opened: an archive, which Files shows
/// as a folder, where Windows has only Explorer for it and the user chose no program.
pub fn opens_in_files(path: &str) -> bool {
    crate::explorerless::in_files(path)
}

/// Whether [`open`] shows something of Explorer's (a folder, by its path or as "::{...}") in
/// one of CrowShell's windows, and not in Explorer's.
pub fn opens_in_ours(target: &str) -> bool {
    matches!(crate::explorerless::instead(target, ""), Ok(Some(_)))
}

/// Runs `program` with `args` (a command line split by the caller), as the shell would; the
/// program may ask for elevation itself. Nothing that is run or opened starts Explorer:
/// `explorerless` says what opens instead.
pub fn run(program: &str, args: &str) -> crate::Result<()> {
    // What Explorer's taskbar did (the Quick Launch's Show desktop): the dock's.
    if let Some(told) = crate::explorerless::tell_dock(program, args) {
        return told;
    }
    if args.is_empty() && is_document(program, &std::env::temp_dir()) {
        remember(program);
    }
    match crate::explorerless::instead(program, args)? {
        Some((exe, args)) => execute(w!("open"), &exe, &args, QUIET),
        None if args.is_empty() && crate::handlers::open_chosen(program) => Ok(()),
        // A file Windows would open in a Store app that can't open now: CrowShell's program.
        None if args.is_empty()
            && let Some(ours) = crate::handlers::instead_of_store_app(program) =>
        {
            execute(w!("open"), &ours?, &format!("\"{program}\""), QUIET)
        }
        // A Store app, which Windows' shell can't start without Explorer.
        None if let Some(app) = without_explorer(program) => crate::storeapps::start(&app, args),
        // A Store app that is another version now, in another folder.
        None if program.contains(r"\WindowsApps\") && is_gone(program) => {
            match crate::packages::app_of(program) {
                Some(id) => execute(w!("open"), &app_target(&id), args, QUIET),
                None => execute(w!("open"), program, args, QUIET),
            }
        }
        // (A program that was updated since it was pinned is somewhere else now.)
        None => {
            let now = crate::versions::is_gone(program)
                .then(|| crate::versions::now(program))
                .flatten();
            let program = now.as_deref().unwrap_or(program);
            let dir = own_folder(program, args);
            execute_in(w!("open"), program, args, QUIET, dir.as_deref())
        }
    }
}

/// The Store app that `program` is, when it has to be started without Explorer.
fn without_explorer(program: &str) -> Option<crate::storeapps::Found> {
    match crate::taskbar::primary() {
        Some(_) => None,
        None => crate::storeapps::find(program),
    }
}

/// The folder a program or script that is opened by itself starts in: the one it is in, as when
/// Explorer opens it. Without that it would start wherever this process is, where a script
/// doesn't find what lies beside it. `None` for all else, and for CrowShell's own. (Pure but
/// for where this program is; unit tested.)
fn own_folder(program: &str, args: &str) -> Option<String> {
    const START: &[&str] = &[
        "exe", "com", "bat", "cmd", "scr", "msi", "ps1", "vbs", "vbe", "js", "jse", "wsf", "hta",
        "py", "pyw", "jar", "ahk",
    ];
    let p = std::path::Path::new(program);
    let ext = p.extension()?.to_string_lossy().to_lowercase();
    if !args.is_empty() || !p.is_absolute() || !START.contains(&ext.as_str()) {
        return None;
    }
    let dir = p.parent()?;
    let me = std::env::current_exe().ok();
    let ours = me.as_ref().and_then(|m| m.parent()) == Some(dir);
    (!ours).then(|| dir.to_string_lossy().into_owned())
}

/// Whether what is opened is one of the user's files: a full path, no program or shortcut, and
/// not something unpacked to be looked at. (Pure but for the question whether it is there;
/// unit tested.)
fn is_document(path: &str, temp: &std::path::Path) -> bool {
    let p = std::path::Path::new(path);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    let program = [
        "exe", "com", "bat", "cmd", "lnk", "url", "msi", "scr", "cpl", "msc",
    ];
    ext.is_some_and(|e| !program.contains(&e.as_str()))
        && p.is_absolute()
        && !p.starts_with(temp)
        && p.is_file()
}

/// Puts a file among the ones used lately, as Explorer does when it opens one (unless the
/// user told Windows not to keep them).
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shaddtorecentdocs>
fn remember(path: &str) {
    use windows::Win32::UI::Shell::{SHARD_PATHW, SHAddToRecentDocs};
    let w = crate::wide(path);
    // SAFETY: the kind says that the pointer is a NUL-terminated path, which outlives the
    // call.
    unsafe { SHAddToRecentDocs(SHARD_PATHW.0 as u32, Some(w.as_ptr().cast())) };
}

/// Runs `program` with `args` as [`run`] does, and waits until it ends, but no longer than
/// `limit`. Worker threads only.
pub fn run_and_wait(program: &str, args: &str, limit: std::time::Duration) -> crate::Result<()> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::Win32::UI::Shell::SEE_MASK_NOCLOSEPROCESS;
    if crate::explorerless::instead(program, args)?.is_some() {
        return run(program, args);
    }
    let program = crate::wide(program);
    let params = crate::wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: QUIET | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `info` and the strings outlive the call; the process handle, where there is
    // one, is ours, waited for and closed once.
    unsafe {
        ShellExecuteExW(&mut info)?;
        if !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, ms);
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// Runs `program` elevated: Windows shows its UAC prompt (`runas` verb), nothing is bypassed.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw>
pub fn run_as(program: &str, args: &str) -> crate::Result<()> {
    match crate::explorerless::instead(program, args)? {
        Some((exe, args)) => execute(w!("open"), &exe, &args, QUIET),
        // (What an administrator's program starts is an administrator's.)
        None if crate::elevated::already()
            && let Some(app) = without_explorer(program) =>
        {
            crate::storeapps::start(&app, args)
        }
        None => execute_in(
            w!("runas"),
            program,
            args,
            SEE_MASK_NOASYNC,
            own_folder(program, args).as_deref(),
        ),
    }
}

/// Opens one of Control Panel's pages that is a window of its own, such as "mmsys.cpl" (or
/// "main.cpl,@1" for another of its windows): those work without Explorer.
/// <https://learn.microsoft.com/en-us/windows/win32/shell/executing-control-panel-items>
pub fn control_panel(page: &str) -> crate::Result<()> {
    let args = format!("shell32.dll,Control_RunDLL {page}");
    let program = crate::elevated::system32("rundll32.exe");
    execute(w!("open"), &program, &args, QUIET)
}

/// Opens one of Windows' own consoles, such as "devmgmt.msc": [`open`] shows CrowShell's window
/// in place of those it has one for.
pub fn console(file: &str) -> crate::Result<()> {
    let file = crate::elevated::system32(file);
    let program = crate::elevated::system32("mmc.exe");
    execute(w!("open"), &program, &format!("\"{file}\""), QUIET)
}

/// Runs one of Windows' own programs of System32 ("colorcpl.exe") itself, where [`run`] would
/// show what CrowShell has in its place: for what is offered as Windows' own. Never Explorer.
pub fn windows_own(file: &str, args: &str) -> crate::Result<()> {
    let program = crate::elevated::system32(file);
    if crate::explorerless::is_explorer(&program) {
        return Err(crate::Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "Explorer is started only for Windows' desktop",
        ));
    }
    execute(w!("open"), &program, args, QUIET)
}

/// Starts Explorer, which becomes the shell when there is no other desktop. Only for a user who
/// asked for Windows' desktop: [`open`] and [`run`] never start it.
pub fn start_explorer() -> crate::Result<()> {
    crate::signin::with_explorer(|| execute(w!("open"), "explorer.exe", "", QUIET))
}

/// Tells the user something, and waits until it was read. Not for threads with windows.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-messageboxw>
pub fn message(title: &str, text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONINFORMATION, MB_SETFOREGROUND, MessageBoxW,
    };
    let (title, text) = (crate::wide(title), crate::wide(text));
    // SAFETY: NUL-terminated strings that outlive the call; no owner.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_ICONINFORMATION | MB_SETFOREGROUND,
        )
    };
}

const QUIET: u32 = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;

fn execute(verb: PCWSTR, program: &str, args: &str, mask: u32) -> crate::Result<()> {
    execute_in(verb, program, args, mask, None)
}

fn execute_in(
    verb: PCWSTR,
    program: &str,
    args: &str,
    mask: u32,
    dir: Option<&str>,
) -> crate::Result<()> {
    let program = crate::wide(program);
    let params = crate::wide(args);
    let dir = dir.map(crate::wide);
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
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings outlive the call; no process handle is requested.
    unsafe { ShellExecuteExW(&mut info) }
}

#[cfg(test)]
mod tests {
    use super::{Bgra, fix_alpha, is_framed, without_frame};

    #[test]
    fn small_icons_lose_the_shells_frame() {
        let px = 60usize;
        let mut b = Bgra {
            width: px as u32,
            height: px as u32,
            data: vec![0; px * px * 4],
        };
        assert!(!is_framed(&b));
        for i in 0..px {
            for (x, y) in [(i, 0), (i, px - 1), (0, i), (px - 1, i)] {
                b.data[(y * px + x) * 4..][..4].copy_from_slice(&[32, 32, 32, 49]);
            }
        }
        // The icon in the middle of it.
        b.data[(30 * px + 30) * 4..][..4].copy_from_slice(&[200, 10, 10, 255]);
        assert!(is_framed(&b));
        let small = Bgra {
            width: 48,
            ..Default::default()
        };
        let got = without_frame(b.clone(), |px| (px == 48).then(|| small.clone()));
        assert_eq!(got, Some(small));
        assert_eq!(without_frame(b.clone(), |_| None), Some(b.clone()));
        // A picture up to its edges is an icon's own.
        for p in b.data.chunks_mut(4) {
            p.copy_from_slice(&[32, 32, 32, 49]);
        }
        assert!(!is_framed(&b));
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
    fn removed_programs_are_gone() {
        let gone = |t: &str| super::is_gone(t);
        assert!(gone(r"C:\No such folder\app.exe"));
        let here = std::env::current_exe().unwrap();
        assert!(!gone(&here.to_string_lossy()));
        // What isn't known stays: a Store app, a part of the shell, another PC's, a folder.
        for t in ["", "Some.App_x!App", "::{26EE}", r"\\pc\a\b.exe", r"C:\x"] {
            assert!(!gone(t), "{t}");
        }
    }

    #[test]
    fn programs_start_in_their_own_folder() {
        let at = |p: &str| super::own_folder(p, "");
        assert_eq!(at(r"C:\Games\x\run.BAT").as_deref(), Some(r"C:\Games\x"));
        assert_eq!(at(r"\\pc\a\b.exe").as_deref(), Some(r"\\pc\a\"));
        assert_eq!(super::own_folder(r"C:\a\b.exe", "-x"), None);
        let me = std::env::current_exe().unwrap();
        // What has one of its own, what is no program, and one of ours.
        for p in ["cmd.exe", r"C:\a\b.lnk", r"C:\a\b.txt", r"C:\a", "x:\\"] {
            assert_eq!(at(p), None, "{p}");
        }
        assert_eq!(at(&me.to_string_lossy()), None);
    }

    /// Really starts a script (without a window), which says where it is.
    #[test]
    #[ignore = "starts Windows Script Host"]
    fn a_script_finds_what_lies_beside_it() {
        let _com = crate::com::init_sta().unwrap();
        let d = std::env::temp_dir().join(format!("crow-start-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let script = d.join("where.vbs");
        let text = "Set f = CreateObject(\"Scripting.FileSystemObject\")\r\n\
            f.CreateTextFile(\"here.txt\").Close\r\n";
        std::fs::write(&script, text).unwrap();
        super::open(&script.to_string_lossy()).unwrap();
        let there = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            d.join("here.txt").is_file()
        });
        let _ = std::fs::remove_dir_all(&d);
        assert!(there);
    }

    #[test]
    fn documents_are_remembered_and_nothing_else() {
        let temp = std::env::temp_dir();
        let f = temp.join(format!("crow-doc-{}.txt", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        let path = f.to_string_lossy();
        let elsewhere = std::path::Path::new(r"C:\nowhere");
        assert!(super::is_document(&path, elsewhere));
        assert!(!super::is_document(&path, &temp));
        std::fs::remove_file(&f).unwrap();
        assert!(!super::is_document(&path, elsewhere));
        for p in [
            "notepad",
            "https://example.com/a.txt",
            r"C:\Windows\explorer.exe",
        ] {
            assert!(!super::is_document(p, elsewhere), "{p}");
        }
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
