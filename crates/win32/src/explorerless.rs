//! What only works while Explorer runs, and what CrowShell opens instead. Windows' Settings,
//! Control Panel and folder windows belong to `explorer.exe`: without it, opening one does
//! nothing, or starts Explorer, which then takes the desktop back. [`crate::shell::open`] and
//! its like ask here first, so no link anywhere can do that: folders open in Files, Windows'
//! Settings in CrowShell's. Only [`crate::shell::start_explorer`] starts Explorer.

use std::path::{Path, PathBuf};

use windows::Win32::UI::Shell::IShellItem;
use windows::core::PCWSTR;

use crate::shell::display_name;

const SETTINGS: &str = "crowshell-settings.exe";
const FILES: &str = "crowshell-files.exe";

/// Windows' Settings pages (after `ms-settings:`, the start is enough; the first that fits)
/// and the CrowShell Settings page for each.
const PAGES: [(&str, &str); 47] = [
    ("about", "system"),
    ("appsfeatures", "apps"),
    ("optionalfeatures", "windows-features"),
    ("appsforwebsites", "default-apps"),
    ("apps-volume", "sound"),
    ("autoplay", "default-apps"),
    ("backup", "account"),
    ("batterysaver", "power"),
    ("bluetooth", "bluetooth"),
    ("colors", "personalization"),
    ("connecteddevices", "bluetooth"),
    ("dateandtime", "date"),
    ("defaultapps", "default-apps"),
    ("delivery-optimization", "windows-update"),
    ("devices-touch", "mouse"),
    ("display", "display"),
    ("easeofaccess-mousepointer", "mouse-pointers"),
    ("easeofaccess", "accessibility"),
    ("emailandaccounts", "account"),
    ("fonts", "fonts"),
    ("keyboard", "language"),
    ("lockscreen", "personalization"),
    ("mousetouchpad", "mouse"),
    ("multitasking", "dock"),
    ("network-proxy", "vpn"),
    ("network-vpn", "vpn"),
    ("network-wifi", "wifi"),
    ("network", "network"),
    ("nightlight", "night-light"),
    ("notifications", "notifications"),
    ("otherusers", "account"),
    ("personalization", "personalization"),
    ("powersleep", "power"),
    ("printers", "printers"),
    ("privacy-notifications", "notifications"),
    ("privacy", "privacy"),
    ("quiethours", "notifications"),
    ("region", "language"),
    ("signinoptions", "account"),
    ("sound", "sound"),
    ("startupapps", "startup"),
    ("storage", "storage"),
    ("taskbar", "dock"),
    ("themes", "themes"),
    ("typing", "language"),
    ("windowsupdate", "windows-update"),
    ("yourinfo", "account"),
];

/// Things other than `ms-settings:` links that are Explorer's, by their file name or URI.
const OTHERS: [(&str, &str); 16] = [
    ("ms-availablenetworks:", "wifi"),
    ("ms-settings-displays-topology:projection", "display"),
    (
        "ms-settings-connectabledevices:devicediscovery",
        "bluetooth",
    ),
    ("ms-contact-support:", "about"),
    ("windowsdefender:", "privacy"),
    ("control", "system"),
    ("control.exe", "system"),
    ("appwiz.cpl", "apps"),
    ("desk.cpl", "display"),
    ("firewall.cpl", "privacy"),
    ("ncpa.cpl", "network"),
    ("powercfg.cpl", "power"),
    ("wscui.cpl", "privacy"),
    ("shell:fonts", "fonts"),
    ("shell:printersfolder", "printers"),
    ("shell:connectionsfolder", "network"),
];

/// What `control.exe` can be told that is a window of its own.
const CONTROLS: [&str; 5] = [
    "mouse",
    "keyboard",
    "international",
    "date/time",
    "userpasswords2",
];

/// The other things it can be told.
const CONTROL_PAGES: [(&str, &str); 8] = [
    ("printers", "printers"),
    ("fonts", "fonts"),
    ("desktop", "personalization"),
    ("color", "personalization"),
    ("netconnections", "network"),
    ("update", "windows-update"),
    ("/name microsoft.networkandsharingcenter", "network"),
    ("/name microsoft.programsandfeatures", "apps"),
];

/// What to run instead: one of CrowShell's programs and its command line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Instead {
    exe: &'static str,
    args: String,
}

/// CrowShell's Settings page for what is Windows' Settings' or Control Panel's. (Pure; unit
/// tested.)
fn settings_page(program: &str, args: &str) -> Option<&'static str> {
    let program = program.trim().trim_matches('"').to_ascii_lowercase();
    if let Some(page) = program.strip_prefix("ms-settings:") {
        let found = PAGES.iter().find(|(p, _)| page.starts_with(p));
        return Some(found.map_or("system", |f| f.1));
    }
    if let Some(app) = program.strip_prefix(r"shell:appsfolder\") {
        let windows = app.starts_with("windows.immersivecontrolpanel_")
            || app == "microsoft.windows.controlpanel";
        return windows.then_some("system");
    }
    let name = program.rsplit(['\\', '/']).next().unwrap_or_default();
    if let Some((_, page)) = OTHERS.iter().find(|(n, _)| *n == program || *n == name)
        && args.trim().is_empty()
    {
        return Some(page);
    }
    if matches!(name, "control" | "control.exe") {
        let a = args.trim().to_ascii_lowercase();
        if CONTROLS.contains(&a.as_str()) {
            return None;
        }
        if a.contains(".cpl") {
            return settings_page(a.split(',').next().unwrap_or_default(), "");
        }
        let found = CONTROL_PAGES.iter().find(|(p, _)| a.starts_with(p));
        return Some(found.map_or("system", |f| f.1));
    }
    None
}

/// What to run instead of `program` with `args`, when it is Explorer's. `is_dir` asks the
/// disk; `resolve` tells where a shortcut points or a shell folder is. (Pure otherwise; unit
/// tested.)
fn find(
    program: &str,
    args: &str,
    is_dir: &dyn Fn(&str) -> bool,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Option<Instead> {
    if let Some(page) = settings_page(program, args) {
        return Some(Instead {
            exe: SETTINGS,
            args: page.into(),
        });
    }
    Some(Instead {
        exe: FILES,
        args: quoted(&explorers(program, args, is_dir, resolve)?),
    })
}

/// A program of CrowShell's, next to this one.
fn ours(exe: &str) -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name(exe);
    p.is_file().then_some(p)
}

/// A disk image (ISO, VHD) that would open in Explorer: the user chose nothing else for it.
fn is_explorers_image(path: &str) -> bool {
    if !crate::diskimage::is_image(path) || !Path::new(path).is_file() {
        return false;
    }
    let Some(ext) = Path::new(path).extension() else {
        return false;
    };
    let ext = format!(".{}", ext.to_string_lossy().to_lowercase());
    if crate::handlers::chosen(&ext).is_some() {
        return false;
    }
    match crate::defaults::default_app(&ext) {
        None => true,
        Some((_, exe)) => exe.is_some_and(|e| e.to_lowercase().ends_with(r"\explorer.exe")),
    }
}

/// The program and command line to run in place of `program` with `args`: `None` is "as it
/// is"; an error, that only Explorer could, which does not run.
pub(crate) fn instead(program: &str, args: &str) -> crate::Result<Option<(String, String)>> {
    if args.trim().is_empty()
        && is_explorers_image(program)
        && let Some(p) = ours(FILES)
    {
        let args = format!("--mount {}", quoted(program));
        return Ok(Some((p.to_string_lossy().into_owned(), args)));
    }
    let resolve = |p: &str| {
        if p.to_ascii_lowercase().ends_with(".lnk") {
            let to = crate::files::link_target(Path::new(p))?;
            Some(to.to_string_lossy().into_owned())
        } else {
            folder_path(p)
        }
    };
    // Full paths only: a word is a program's name, whatever folders are around.
    let is_dir = |p: &str| Path::new(p).is_absolute() && Path::new(p).is_dir();
    let Some(i) = find(program, args, &is_dir, &resolve) else {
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
            "shell:recent" => Some("shell:Recent".into()),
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
    use super::*;

    /// What would start Explorer, on a made-up disk.
    fn shown(program: &str, args: &str) -> Option<String> {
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
        ] {
            assert_eq!(shown(program, args), None, "{program} {args}");
        }
    }

    #[test]
    fn folders_are_one_argument() {
        assert_eq!(quoted(r"C:\a b"), r#""C:\a b""#);
        assert_eq!(quoted(r"C:\"), r#""C:\\""#);
        assert_eq!(quoted(""), "");
    }

    fn page(program: &str, args: &str) -> Option<String> {
        let i = find(program, args, &|_| false, &|_| None)?;
        (i.exe == SETTINGS).then_some(i.args)
    }

    #[test]
    fn windows_settings_is_ours() {
        for (program, args, want) in [
            ("ms-settings:", "", "system"),
            ("ms-settings:sound", "", "sound"),
            ("ms-settings:network-vpn", "", "vpn"),
            ("ms-settings:network-status", "", "network"),
            ("ms-settings:privacy-notifications", "", "notifications"),
            ("ms-settings:themes", "", "themes"),
            ("ms-settings:anything", "", "system"),
            ("MS-AvailableNetworks:", "", "wifi"),
            ("control", "", "system"),
            (r"C:\Windows\System32\ncpa.cpl", "", "network"),
            ("control.exe", "printers", "printers"),
            ("control.exe", "ncpa.cpl,,1", "network"),
            ("control.exe", "/name Microsoft.Anything", "system"),
            (
                r"shell:AppsFolder\windows.immersivecontrolpanel_x!y",
                "",
                "system",
            ),
        ] {
            let found = page(program, args);
            assert_eq!(found.as_deref(), Some(want), "{program} {args}");
        }
        // Those that are windows of their own work without Explorer.
        for (program, args) in [
            ("mmsys.cpl", ""),
            ("control.exe", "main.cpl"),
            ("control", "keyboard"),
            (r"shell:AppsFolder\Some.App_x!App", ""),
        ] {
            let found = find(program, args, &|_| false, &|_| None);
            assert_eq!(found, None, "{program} {args}");
        }
    }
}
