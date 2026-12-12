//! What only works while Explorer runs, and what CrowShell opens instead. Windows' Settings,
//! Control Panel and folder windows belong to `explorer.exe`: without it, opening one does
//! nothing, or starts Explorer, which then takes the desktop back. [`crate::shell::open`] and
//! its like ask here first, so no link anywhere can do that: folders open in Files, Windows'
//! Settings in CrowShell's, and so do archives and whatever else has Explorer for its program.
//! Only [`crate::shell::start_explorer`] starts Explorer.

use std::path::{Path, PathBuf};

use windows::Win32::UI::Shell::IShellItem;
use windows::core::PCWSTR;

use crate::shell::display_name;

const FILES: &str = "crowshell-files.exe";

/// What to run instead: one of CrowShell's programs and its command line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Instead {
    exe: &'static str,
    args: String,
}

/// What there is to ask about names; the tests make it up.
struct Ask<'a> {
    /// Whether it is a folder on the disk.
    is_dir: &'a dyn Fn(&str) -> bool,
    /// Where a shortcut points, or a shell folder or a library is.
    resolve: &'a dyn Fn(&str) -> Option<String>,
    /// Whether Windows opens such files (".zip") or links ("search") with Explorer.
    by_explorer: &'a dyn Fn(&str) -> bool,
}

/// What to run instead of `program` with `args`, when it is Explorer's. (Pure but for what
/// it asks; unit tested.)
fn find(program: &str, args: &str, ask: &Ask<'_>) -> Option<Instead> {
    find_in(program, args, ask, true)
}

/// [`find`]; `urls`: whether an internet shortcut is followed to its address. It is once at
/// most: one whose address is itself (or another that leads back, in quotes or not) would go
/// round until the stack overflows.
fn find_in(program: &str, args: &str, ask: &Ask<'_>, urls: bool) -> Option<Instead> {
    if let Some((exe, args)) = crate::instead::ours(program, args) {
        return Some(Instead { exe, args });
    }
    // A shortcut to one of them.
    if program.to_ascii_lowercase().ends_with(".lnk")
        && let Some((exe, args)) =
            (ask.resolve)(program).and_then(|to| crate::instead::ours(&to, args))
    {
        return Some(Instead { exe, args });
    }
    // An internet shortcut to one of them ("URL=ms-settings:display"), or to a folder: what
    // Windows does with its address goes to Explorer too.
    if urls
        && program
            .trim()
            .trim_matches('"')
            .to_ascii_lowercase()
            .ends_with(".url")
        && let Some(to) = (ask.resolve)(program.trim().trim_matches('"'))
        && !to.trim().to_ascii_lowercase().ends_with(".url")
        && let Some(i) = find_in(&to, args, ask, false)
    {
        return Some(i);
    }
    // A page of Windows' that Explorer is told to open: "explorer.exe ms-settings:display",
    // "explorer shell:::{26EE0668-...}" (Control Panel).
    let told = args.trim().trim_matches('"');
    if is_explorer(program.trim())
        && !told.starts_with('/')
        && let Some((exe, args)) = crate::instead::ours(told, "")
    {
        return Some(Instead { exe, args });
    }
    let to = explorers(program, args, ask)?;
    // Something in the folder is to be selected.
    let item = selected(args).filter(|_| is_explorer(program.trim()) && !to.is_empty());
    if let Some(item) = item {
        let args = format!("--select {}", quoted(item));
        return Some(Instead { exe: FILES, args });
    }
    let args = match image(&to) {
        // A disk image becomes a drive.
        true => format!("--mount {}", quoted(&to)),
        false => quoted(&to),
    };
    Some(Instead { exe: FILES, args })
}

/// Whether a file is a disk image. (Pure.)
fn image(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    extension(&lower).is_some_and(|e| [".iso", ".img", ".vhd", ".vhdx"].contains(&e))
}

/// A program of CrowShell's, next to this one.
fn ours(exe: &str) -> Option<PathBuf> {
    crate::filesapp::companion(exe)
}

/// The program and command line to run in place of `program` with `args`: `None` is "as it
/// is"; an error, that only Explorer could, which does not run.
pub(crate) fn instead(program: &str, args: &str) -> crate::Result<Option<(String, String)>> {
    /// A shortcut may lead to a shortcut, and that to the first one.
    const FAR: usize = 4;
    let (mut program, mut args) = (program.to_string(), args.to_string());
    let mut led = false;
    for _ in 0..FAR {
        let Some(t) = leads_to(&program, &args) else {
            break;
        };
        (program, args) = t;
        led = true;
    }
    let there = || (program.clone(), args.clone());
    Ok(instead_of(&program, &args)?.or_else(|| led.then(there)))
}

/// What a program that is Explorer, or a shortcut to it, is told to open: as many shortcuts
/// to Store apps are made ("explorer.exe shell:AppsFolder\..."), and to folders.
fn leads_to(program: &str, args: &str) -> Option<(String, String)> {
    let name = program.trim().trim_matches('"');
    if is_explorer(name) {
        let is_file = |p: &str| Path::new(p).is_absolute() && Path::new(p).is_file();
        return handed_on(args, &is_file).map(|t| (t, String::new()));
    }
    if !args.is_empty() || !name.to_ascii_lowercase().ends_with(".lnk") {
        return None;
    }
    let s = crate::shortcut::read(Path::new(name)).ok()?;
    is_explorer(&s.target).then_some((s.target, s.args))
}

/// What Explorer passes on to others of what it is told: an app, an address, a file that is
/// no folder of its. (Pure but for the question; unit tested.)
fn handed_on(args: &str, is_file: &dyn Fn(&str) -> bool) -> Option<String> {
    let p = args.trim();
    // "/select,..." and "/e,..." are about folders.
    let p = p.strip_prefix('"').map_or(p, |q| q.trim_end_matches('"'));
    let app = p
        .get(..17)
        .filter(|a| a.eq_ignore_ascii_case(r"shell:appsfolder\") && !is_explorer(&p[17..]));
    (app.is_some() || p.contains("://") && !p.starts_with('/') || is_file(p)).then(|| p.to_string())
}

fn instead_of(program: &str, args: &str) -> crate::Result<Option<(String, String)>> {
    let resolve = |p: &str| {
        let lower = p.to_ascii_lowercase();
        if lower.ends_with(".library-ms") {
            library_folder(p)
        } else if lower.ends_with(".lnk") {
            let to = crate::files::link_target(Path::new(p))?;
            Some(to.to_string_lossy().into_owned())
        } else if lower.ends_with(".url") {
            url_of(Path::new(p))
        } else {
            folder_path(p)
        }
    };
    if let Some(t) = crate::handoff::instead(program, args) {
        return Ok(Some(t));
    }
    // Full paths only: a word is a program's name, whatever folders are around.
    let is_dir = |p: &str| Path::new(p).is_absolute() && Path::new(p).is_dir();
    let ask = Ask {
        is_dir: &is_dir,
        resolve: &resolve,
        by_explorer: &by_explorer,
    };
    let Some(i) = find(program, args, &ask) else {
        return Ok(None);
    };
    match ours(i.exe) {
        Some(p) => Ok(Some((p.to_string_lossy().into_owned(), i.args))),
        None if crate::taskbar::primary().is_some() => Ok(None),
        None => Err(crate::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "it needs Explorer, which does not run",
        )),
    }
}

/// The address an internet shortcut (a `.url` file) leads to.
fn url_of(file: &Path) -> Option<String> {
    use std::io::Read;
    if !file.is_absolute() {
        return None;
    }
    // A few lines: what is much more is no shortcut.
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    url_in(&bytes)
}

/// The `URL=` of an internet shortcut's `[InternetShortcut]`. (Pure; unit tested.)
fn url_in(bytes: &[u8]) -> Option<String> {
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_le_bytes(c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    let mut ours = false;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{FEFF}');
        if let Some(section) = line.strip_prefix('[') {
            ours = section
                .trim_end_matches(']')
                .trim()
                .eq_ignore_ascii_case("InternetShortcut");
        } else if ours
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("URL")
        {
            let value = value.trim();
            return (!value.is_empty()).then(|| value.to_string());
        }
    }
    None
}

/// Kinds of files that are folders of Explorer's: archives, which Files shows as folders too.
pub(crate) const ARCHIVES: &[&str] = &[
    ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".bz2", ".tbz", ".tbz2", ".xz", ".txz", ".zst",
    ".tzst", ".cab", ".cpio", ".nupkg", ".lzh", ".lha", ".xar",
];
/// Those that are lists of folders, or of what Explorer found.
const LISTS: &[&str] = &[
    ".library-ms",
    ".search-ms",
    ".searchconnector-ms",
    ".osdx",
    ".scf",
];

/// Whether Windows opens files of a kind (".zip") or links ("search") with Explorer, or an
/// archive with nothing; unless the user chose a program for them.
fn by_explorer(assoc: &str) -> bool {
    if crate::handlers::chosen(assoc).is_some_and(|id| !is_explorer(&id)) {
        return false;
    }
    match crate::defaults::program(assoc) {
        Some(p) => is_explorer(&p),
        None => ARCHIVES.contains(&assoc),
    }
}

/// Whether a file opens in CrowShell's Files as a folder, as an archive does (unless the user
/// has a program for it).
pub(crate) fn in_files(path: &str) -> bool {
    if image(path) {
        return false;
    }
    let ext = extension(&path.to_ascii_lowercase()).map(str::to_string);
    ext.is_some_and(|e| by_explorer(&e))
}

/// ".zip" of "c:\a.b\c.zip". (Pure.)
fn extension(path: &str) -> Option<&str> {
    let name = path.rsplit(['\\', '/']).next()?;
    name.rfind('.').filter(|i| *i > 0).map(|i| &name[i..])
}

pub(crate) fn is_explorer(program: &str) -> bool {
    let p = program.trim_matches('"').to_ascii_lowercase();
    let name = p.rsplit(['\\', '/']).next().unwrap_or("");
    name == "explorer.exe" || name == "explorer"
}

/// The folder a library saves to.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllibrary-getdefaultsavefolder>
fn library_folder(file: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STGM_READ};
    use windows::Win32::UI::Shell::{
        DSFT_DETECT, IShellLibrary, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, ShellLibrary,
    };
    let w = crate::wide(file);
    // SAFETY: COM is initialized on this thread, as in `folder_path`; interfaces are released
    // on drop.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let lib: IShellLibrary =
            CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER).ok()?;
        lib.LoadLibraryFromItem(&item, STGM_READ.0).ok()?;
        let folder: IShellItem = lib.GetDefaultSaveFolder(DSFT_DETECT).ok()?;
        display_name(&folder, SIGDN_FILESYSPATH)
    }
}

/// The folder a search link is about: "search-ms:query=x&crumb=location:C%3A%5Ca".
/// (Pure; unit tested.)
fn search_folder(link: &str) -> Option<String> {
    let plain = unescape(link);
    let at = plain.to_ascii_lowercase().find("location:")? + "location:".len();
    let rest = &plain[at..];
    Some(rest.split('&').next().unwrap_or(rest).to_string())
}

/// Takes "%20" and the like apart.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = s.get(i + 1..i + 3).filter(|_| b[i] == b'%');
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `path` as one argument: a trailing backslash ("C:\") would escape the closing quote.
fn quoted(path: &str) -> String {
    match path {
        "" => String::new(),
        p if p.ends_with('\\') => format!("\"{p}\\\""),
        p => format!("\"{p}\""),
    }
}

/// Where a shell folder named like `shell:Downloads` or `::{...}` is, when it is on disk.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-shcreateitemfromparsingname>
pub(crate) fn folder_path(name: &str) -> Option<String> {
    use windows::Win32::UI::Shell::{SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
    let name = crate::wide(name);
    // SAFETY: COM is initialized on this thread, as ShellExecute asks too; the string is
    // NUL-terminated and outlives the call.
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }.ok()?;
    display_name(&item, SIGDN_FILESYSPATH)
}

/// Whether Windows would start Explorer for `program` and `args`, and the folder (or archive)
/// it would show (empty: none in particular). Pure but for what it asks; unit tested.
fn explorers(program: &str, args: &str, ask: &Ask<'_>) -> Option<String> {
    let Ask {
        is_dir,
        resolve,
        by_explorer,
    } = ask;
    let t = program.trim().trim_matches('"');
    let lower = t.to_ascii_lowercase();
    // A file with its full path: a word is a program's name.
    let kind = |p: &str| {
        let p = p.to_ascii_lowercase();
        let full = p.starts_with(r"\\") || p.get(1..3) == Some(r":\");
        extension(&p).filter(|_| full).map(str::to_string)
    };
    if let Some(app) = lower.strip_prefix(r"shell:appsfolder\") {
        return match app {
            "microsoft.windows.explorer" => Some(String::new()),
            _ => is_explorer(app).then(String::new),
        };
    }
    if is_explorer(t) {
        return Some(explorer_folder(args, ask));
    }
    if lower.starts_with("shell:") || t.starts_with("::{") {
        let name = match lower.strip_prefix("shell:") {
            Some(id) if id.starts_with("::{") => id,
            _ => lower.as_str(),
        };
        return match name {
            // This PC, Home, Quick access, the libraries: what Explorer shows by itself.
            "shell:mycomputerfolder" | "::{20d04fe0-3aea-1069-a2d8-08002b30309d}" => {
                Some("crow:ThisPC".into())
            }
            "::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"
            | "::{679f85cb-0220-4080-b29b-5540cc05aab6}"
            | "::{031e4825-7b94-4dc3-b131-e946b44c8dd5}" => Some(String::new()),
            "shell:recyclebinfolder" | "::{645ff040-5081-101b-9f08-00aa002f954e}" => {
                Some("shell:RecycleBinFolder".into())
            }
            "shell:recent" | "::{22877a6d-37a1-461a-91b0-dbda5aaebc99}" => {
                Some("shell:Recent".into())
            }
            _ => resolve(t).filter(|p| is_dir(p)),
        };
    }
    if ["search:", "search-ms:"]
        .iter()
        .any(|s| lower.starts_with(s))
    {
        let folder = search_folder(t).filter(|p| is_dir(p));
        return Some(folder.unwrap_or_default());
    }
    if lower.starts_with("file:///") {
        let p = unescape(&t[8..]).replace('/', "\\");
        return (is_dir(&p) || kind(&p).is_some_and(|e| by_explorer(&e))).then_some(p);
    }
    if lower.ends_with(".lnk") {
        let to = resolve(t)?;
        return if is_dir(&to) || kind(&to).is_some_and(|e| by_explorer(&e)) {
            Some(to)
        } else {
            is_explorer(&to).then(String::new)
        };
    }
    if is_dir(t) {
        return Some(t.to_string());
    }
    let ext = kind(t)?;
    if LISTS.contains(&ext.as_str()) {
        return Some(resolve(t).filter(|p| is_dir(p)).unwrap_or_default());
    }
    by_explorer(&ext).then(|| t.to_string())
}

/// What Explorer is told to select: "C:\a\b.txt" of `/select,"C:\a\b.txt"`. (Pure; unit
/// tested.)
fn selected(args: &str) -> Option<&str> {
    let args = args.trim();
    let word = args
        .get(..7)
        .filter(|w| w.eq_ignore_ascii_case("/select"))?;
    let p = args[word.len()..].trim_start_matches([',', ' ']);
    let p = p.trim().trim_matches('"');
    (!p.is_empty()).then_some(p)
}

/// The folder in Explorer's command line (`/select,"C:\a\b.txt"`, `/e,C:\`, `shell:Downloads`).
fn explorer_folder(args: &str, ask: &Ask<'_>) -> String {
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
        Some(d) if (ask.is_dir)(d) => d.to_string(),
        Some(d) if d.to_ascii_lowercase().starts_with("shell:") => {
            explorers(d, "", ask).unwrap_or_default()
        }
        // "/idlist,:0:0,C:\a.zip", as archives are opened.
        Some(d) if !select => {
            let file = d.rsplit(',').next().unwrap_or(d).trim_matches('"');
            match file.to_ascii_lowercase().ends_with(".exe") {
                true => String::new(),
                false => explorers(file, "", ask).unwrap_or_default(),
            }
        }
        _ => String::new(),
    }
}

/// What Explorer's taskbar did for the Quick Launch's "Show desktop" and "Switch between
/// windows" (shortcuts to shell objects of its, or Windows XP's `.scf` files), which without
/// Explorer nobody does: the dock does them, told by [`DOCK_DOES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockDoes {
    ShowDesktop = 1,
    Switch = 2,
}

/// The message the dock is posted with a [`DockDoes`] for its `wparam`.
pub const DOCK_DOES: &str = "CrowShell.Dock.Does";

impl DockDoes {
    pub fn from_wparam(w: usize) -> Option<Self> {
        match w {
            1 => Some(DockDoes::ShowDesktop),
            2 => Some(DockDoes::Switch),
            _ => None,
        }
    }

    /// Of a shell object's name: "::{3080F90D-...}", or "shell:::{...}". (Pure; unit tested.)
    fn of_object(name: &str) -> Option<Self> {
        let n = name.trim().trim_matches('"').to_ascii_lowercase();
        let n = n.strip_prefix("shell:").unwrap_or(&n);
        match n {
            "::{3080f90d-d7ad-11d9-bd98-0000947b0257}" => Some(DockDoes::ShowDesktop),
            "::{3080f90e-d7ad-11d9-bd98-0000947b0257}" => Some(DockDoes::Switch),
            _ => None,
        }
    }

    /// Of an `.scf` file's text: "[Shell] Command=2" shows the desktop, "Command=3" switches.
    /// (Pure; unit tested.)
    fn of_scf(text: &str) -> Option<Self> {
        let mut shell = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                shell = line.eq_ignore_ascii_case("[shell]");
            } else if shell
                && let Some((k, v)) = line.split_once('=')
                && k.trim().eq_ignore_ascii_case("command")
            {
                return match v.trim() {
                    "2" => Some(DockDoes::ShowDesktop),
                    "3" => Some(DockDoes::Switch),
                    _ => None,
                };
            }
        }
        None
    }
}

/// What the dock is to do for `program` (a shortcut, an `.scf` file or a shell object's
/// name), when Explorer is not there to.
fn for_dock(program: &str, args: &str) -> Option<DockDoes> {
    if !args.trim().is_empty() {
        return None;
    }
    let p = program.trim().trim_matches('"');
    let lower = p.to_ascii_lowercase();
    let does = if lower.ends_with(".lnk") {
        crate::shortcut::shell_object(Path::new(p)).and_then(|o| DockDoes::of_object(&o))
    } else if lower.ends_with(".scf") {
        let bytes = std::fs::read(p).ok()?;
        let text = match bytes.strip_prefix(&[0xFF, 0xFE]) {
            Some(wide) => {
                let (pairs, _) = wide.as_chunks::<2>();
                let units: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
                String::from_utf16_lossy(&units)
            }
            None => String::from_utf8_lossy(&bytes).into_owned(),
        };
        DockDoes::of_scf(&text)
    } else {
        DockDoes::of_object(p)
    };
    does.filter(|_| crate::taskbar::primary().is_none())
}

/// Tells the dock what to do in Explorer's place, where `program` is such a thing: `None`
/// when it is not, an error when there is no dock either.
pub(crate) fn tell_dock(program: &str, args: &str) -> Option<crate::Result<()>> {
    let does = for_dock(program, args)?;
    let told = crate::Hwnd::find_by_class("CrowShell.Dock")
        .is_some_and(|h| h.post(crate::msg::register(DOCK_DOES), does as usize, 0));
    Some(match told {
        true => Ok(()),
        false => Err(crate::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "it is the taskbar's, and neither the dock nor Explorer runs",
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_taskbar_does_is_the_docks() {
        let show = "::{3080F90D-D7AD-11D9-BD98-0000947B0257}";
        assert_eq!(DockDoes::of_object(show), Some(DockDoes::ShowDesktop));
        let switch = "shell:::{3080f90e-d7ad-11d9-bd98-0000947b0257}";
        assert_eq!(DockDoes::of_object(switch), Some(DockDoes::Switch));
        assert_eq!(DockDoes::of_object(r"C:\Users"), None);
        assert_eq!(
            DockDoes::of_object("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
            None
        );
        // Windows XP's Show Desktop.scf, and one that is no such thing.
        let xp = "[Shell]\r\nCommand=2\r\nIconFile=explorer.exe,3\r\n[Taskbar]\r\nCommand=ToggleDesktop\r\n";
        assert_eq!(DockDoes::of_scf(xp), Some(DockDoes::ShowDesktop));
        assert_eq!(
            DockDoes::of_scf("[Shell]\nCommand = 3\n"),
            Some(DockDoes::Switch)
        );
        assert_eq!(DockDoes::of_scf("[Taskbar]\nCommand=2\n"), None);
        assert_eq!(DockDoes::of_scf(""), None);
        for d in [DockDoes::ShowDesktop, DockDoes::Switch] {
            assert_eq!(DockDoes::from_wparam(d as usize), Some(d));
        }
        assert_eq!(DockDoes::from_wparam(0), None);
    }

    /// The shortcuts Windows puts in the Quick Launch folder (reads this PC, changes nothing).
    #[test]
    #[ignore = "reads this PC"]
    fn quick_launch_shortcuts_are_the_docks() {
        let _com = crate::com::init_sta();
        let appdata = std::env::var("APPDATA").unwrap();
        let dir = Path::new(&appdata).join(r"Microsoft\Internet Explorer\Quick Launch");
        for (name, does) in [
            ("Shows Desktop.lnk", DockDoes::ShowDesktop),
            ("Window Switcher.lnk", DockDoes::Switch),
        ] {
            let object = crate::shortcut::shell_object(&dir.join(name));
            assert_eq!(object.as_deref().and_then(DockDoes::of_object), Some(does));
        }
    }

    /// What would start Explorer, on a made-up disk.
    fn shown(program: &str, args: &str) -> Option<String> {
        let dir = |p: &str| matches!(p, r"C:\" | r"C:\Users" | r"D:\My Games" | r"C:\Downloads");
        let by_explorer = |k: &str| matches!(k, ".zip" | ".cab");
        let resolve = |p: &str| match p {
            r"C:\games.lnk" => Some(r"D:\My Games".into()),
            r"C:\zip.lnk" => Some(r"C:\a.zip".into()),
            r"C:\Docs.library-ms" => Some(r"C:\Users".into()),
            r"C:\explore.lnk" => Some(r"C:\Windows\explorer.exe".into()),
            r"C:\app.lnk" => Some(r"C:\app.exe".into()),
            "shell:Downloads" => Some(r"C:\Downloads".into()),
            _ => None,
        };
        let ask = Ask {
            is_dir: &dir,
            resolve: &resolve,
            by_explorer: &by_explorer,
        };
        explorers(program, args, &ask)
    }

    #[test]
    fn explorer_selects() {
        for (args, item) in [
            (r#"/select,"C:\a b\c.txt""#, Some(r"C:\a b\c.txt")),
            (r"/SELECT, C:\x.txt", Some(r"C:\x.txt")),
            ("/select,", None),
            (r"C:\x", None),
            ("", None),
        ] {
            assert_eq!(selected(args), item, "{args}");
        }
        let ask = Ask {
            is_dir: &|p| p == r"C:\a",
            resolve: &|_| None,
            by_explorer: &|_| false,
        };
        let args = |a: &str| find("explorer.exe", a, &ask).map(|i| i.args);
        assert_eq!(
            args(r"/select,C:\a\b.txt").as_deref(),
            Some(r#"--select "C:\a\b.txt""#)
        );
        // Not in a folder that is there.
        assert_eq!(args(r"/select,C:\gone\b.txt").as_deref(), Some(""));
        assert_eq!(args(r"C:\a").as_deref(), Some(r#""C:\a""#));
        // Pages of Windows' that Explorer is told to open are CrowShell's, not a folder.
        let to = |a: &str| find("explorer.exe", a, &ask).map(|i| format!("{} {}", i.exe, i.args));
        let settings = |page: &str| Some(format!("crowshell-settings.exe {page}"));
        assert_eq!(to("ms-settings:display"), settings("display"));
        assert_eq!(to(r#""ms-settings:network-wifi""#), settings("wifi"));
        assert_eq!(
            to("shell:::{26EE0668-A00A-44D7-9371-BEB064C98683}"),
            settings("system")
        );
        assert_eq!(to("ms-availablenetworks:"), settings("wifi"));
        assert_eq!(to("").as_deref(), Some("crowshell-files.exe "));
    }

    #[test]
    fn explorer_hands_on_what_is_no_folder() {
        let is_file = |p: &str| p == r"C:\a b.txt";
        let on = |args: &str| handed_on(args, &is_file);
        for (args, to) in [
            (
                r"shell:AppsFolder\Some.App_x!App",
                r"shell:AppsFolder\Some.App_x!App",
            ),
            (
                r#""shell:appsfolder\Some.App_x!App""#,
                r"shell:appsfolder\Some.App_x!App",
            ),
            ("https://example.com/a?b=c", "https://example.com/a?b=c"),
            ("steam://rungameid/10", "steam://rungameid/10"),
            (r#""C:\a b.txt""#, r"C:\a b.txt"),
        ] {
            assert_eq!(on(args).as_deref(), Some(to), "{args}");
        }
        for args in [
            "",
            r"C:\Users",
            r#"/select,"C:\a b.txt""#,
            r"/e,C:\",
            "shell:Downloads",
            r"shell:AppsFolder\Microsoft.Windows.Explorer",
            "::{645FF040-5081-101B-9F08-00AA002F954E}",
        ] {
            let app = args.ends_with("Explorer");
            assert_eq!(on(args).is_some(), app, "{args}");
        }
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
            (
                "::{645FF040-5081-101B-9F08-00AA002F954E}",
                "",
                "shell:RecycleBinFolder",
            ),
            // This PC, and Home, which Explorer starts with.
            (
                "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                "",
                "crow:ThisPC",
            ),
            (
                "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                "",
                "crow:ThisPC",
            ),
            ("::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}", "", ""),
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
            // What has Explorer for its program.
            (r"C:\a.zip", "", r"C:\a.zip"),
            (r#""C:\a b\A.ZIP""#, "", r"C:\a b\A.ZIP"),
            (r"\\pc\share\a.cab", "", r"\\pc\share\a.cab"),
            ("file:///C:/a%20b.zip", "", r"C:\a b.zip"),
            (r"C:\zip.lnk", "", r"C:\a.zip"),
            ("explorer.exe", r"/idlist,:12:34,C:\a.zip", r"C:\a.zip"),
            ("explorer.exe", r#""C:\a.zip""#, r"C:\a.zip"),
            (r"C:\Docs.library-ms", "", r"C:\Users"),
            (r"C:\gone.library-ms", "", ""),
            (r"C:\x.search-ms", "", ""),
            (r"C:\Show Desktop.scf", "", ""),
            (
                "search-ms:displayname=x&crumb=kind%3Apics&crumb=location:C%3A%5CUsers",
                "",
                r"C:\Users",
            ),
            ("search:query=x", "", ""),
        ] {
            assert_eq!(
                shown(program, args).as_deref(),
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
            // An archive with a program of its own, and one that is only a word.
            (r"C:\a.7z", ""),
            ("a.zip", ""),
            (r"C:\zip", ""),
        ] {
            assert_eq!(shown(program, args), None, "{program} {args}");
        }
    }

    #[test]
    fn disk_images_become_drives() {
        let no = |_: &str| false;
        let ask = Ask {
            is_dir: &no,
            resolve: &|_| None,
            by_explorer: &|k| matches!(k, ".iso" | ".zip"),
        };
        let args = |p: &str| find(p, "", &ask).map(|i| i.args);
        let iso = args(r"C:\a b.ISO");
        assert_eq!(iso.as_deref(), Some(r#"--mount "C:\a b.ISO""#));
        assert_eq!(args(r"C:\a.zip").as_deref(), Some(r#""C:\a.zip""#));
        // It has a program of its own.
        assert_eq!(args(r"C:\a.vhd"), None);
        assert!(!in_files(r"C:\a.iso"));
    }

    /// An internet shortcut to a page of Windows' Settings opens CrowShell's; one to the web
    /// as Windows opens it.
    #[test]
    fn internet_shortcuts() {
        let text = "[{000214A0-0000-0000-C000-000000000046}]\r\nProp3=19,11\r\n\
                    [InternetShortcut]\r\nIDList=\r\nurl = ms-settings:display\r\n";
        assert_eq!(
            url_in(text.as_bytes()).as_deref(),
            Some("ms-settings:display")
        );
        let wide: Vec<u8> = [0xFEFF]
            .into_iter()
            .chain("[InternetShortcut]\nURL=ms-settings-wifi:".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(url_in(&wide).as_deref(), Some("ms-settings-wifi:"));
        // Only in its own part, and not empty.
        assert_eq!(url_in(b"[Other]\nURL=ms-settings:display"), None);
        assert_eq!(url_in(b"[InternetShortcut]\nURL=\n"), None);
        assert_eq!(url_in(b"\xFF\xFE\x00"), None);

        let resolve = |p: &str| match p {
            r"C:\Display.url" => Some("ms-settings:display".to_string()),
            r"C:\Wifi.url" => Some("ms-settings-wifi:".into()),
            r"C:\Users.url" => Some("file:///C:/Users".into()),
            r"C:\Web.url" => Some("https://example.com/".into()),
            r"C:\Self.url" => Some("file:///C:/Self.url".into()),
            _ => None,
        };
        let ask = Ask {
            is_dir: &|p| p == r"C:\Users",
            resolve: &resolve,
            by_explorer: &|_| false,
        };
        let to = |p: &str| find(p, "", &ask).map(|i| format!("{} {}", i.exe, i.args));
        let settings = |page: &str| Some(format!("crowshell-settings.exe {page}"));
        assert_eq!(to(r"C:\Display.url"), settings("display"));
        assert_eq!(to(r#""C:\Wifi.url""#), settings("wifi"));
        assert_eq!(
            to(r"C:\Users.url").as_deref(),
            Some(r#"crowshell-files.exe "C:\Users""#)
        );
        assert_eq!(to(r"C:\Web.url"), None);
        assert_eq!(to(r"C:\Self.url"), None);
        assert_eq!(to(r"C:\Gone.url"), None);
    }

    /// An internet shortcut whose address is itself, or another that leads back, in quotes or
    /// not: opening it is left to Windows, and nothing goes round and round (the stack would
    /// overflow, and with it the dock or Files).
    #[test]
    fn internet_shortcuts_that_lead_to_themselves() {
        let resolve = |p: &str| match p {
            r"C:\Self.url" => Some(r#""C:\Self.url""#.to_string()),
            r"C:\A.url" => Some(r#""C:\B.url""#.into()),
            r"C:\B.url" => Some(r#""C:\A.url""#.into()),
            r"C:\Spaced.url" => Some(r#"" "C:\Spaced.url" ""#.into()),
            _ => None,
        };
        let ask = Ask {
            is_dir: &|_| false,
            resolve: &resolve,
            by_explorer: &|_| false,
        };
        for p in [r"C:\Self.url", r"C:\A.url", r"C:\Spaced.url"] {
            assert_eq!(find(p, "", &ask), None, "{p}");
        }
    }

    #[test]
    fn kinds_of_files() {
        assert_eq!(extension(r"c:\a.b\c.zip"), Some(".zip"));
        assert_eq!(extension(r"c:\a.b\c"), None);
        assert_eq!(extension(r"c:\.zip"), None);
        assert_eq!(unescape("a%20b%C3%A4%zz%"), "a bä%zz%");
        assert!(is_explorer(r#""C:\Windows\Explorer.EXE""#));
        assert!(!is_explorer(r"C:\Windows\iexplorer.exe"));
    }

    /// What opens in Files on this PC. Only reads.
    #[test]
    #[ignore = "asks this PC"]
    fn kinds_that_open_in_files() {
        for e in ARCHIVES
            .iter()
            .chain(LISTS)
            .chain(&[".iso", ".jar", ".txt", "search"])
        {
            let program = crate::defaults::program(e);
            println!("{e}: {} ({program:?})", by_explorer(e));
        }
    }

    #[test]
    fn folders_are_one_argument() {
        assert_eq!(quoted(r"C:\a b"), r#""C:\a b""#);
        assert_eq!(quoted(r"C:\"), r#""C:\\""#);
        assert_eq!(quoted(""), "");
    }
}
