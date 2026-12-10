//! What only works while Explorer runs, and what CrowShell opens instead. Windows' Settings,
//! Control Panel and folder windows belong to `explorer.exe`: without it, opening one does
//! nothing, or starts Explorer, which then takes the desktop back. [`crate::shell::open`] and
//! [`crate::shell::run`] ask here first, so no link anywhere can do that.

use std::path::{Path, PathBuf};

const SETTINGS: &str = "crowshell-settings.exe";
const FILES: &str = "crowshell-files.exe";

/// Windows' Settings pages (after `ms-settings:`, the start is enough; the first that fits)
/// and the CrowShell Settings page for each.
const PAGES: [(&str, &str); 45] = [
    ("about", "system"),
    ("appsfeatures", "apps"),
    ("optionalfeatures", "apps"),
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
pub struct Instead {
    pub exe: &'static str,
    pub args: String,
}

impl Instead {
    fn settings(page: &str) -> Self {
        Self {
            exe: SETTINGS,
            args: page.into(),
        }
    }

    fn files(dir: &str) -> Self {
        // A trailing backslash ("C:\") would escape the closing quote: double it.
        let end = if dir.ends_with('\\') { "\\" } else { "" };
        Self {
            exe: FILES,
            args: match dir {
                "" => String::new(),
                d => format!("\"{d}{end}\""),
            },
        }
    }
}

/// What to run instead of `program` with `args`, when it is Explorer's. `is_dir` says whether
/// a path is a folder. (Pure; unit tested.)
fn instead(program: &str, args: &str, is_dir: impl Fn(&str) -> bool) -> Option<Instead> {
    let program = program.trim().trim_matches('"');
    let lower = program.to_ascii_lowercase();
    if let Some(page) = lower.strip_prefix("ms-settings:") {
        let found = PAGES.iter().find(|(p, _)| page.starts_with(p));
        return Some(Instead::settings(found.map_or("system", |f| f.1)));
    }
    let name = lower.rsplit(['\\', '/']).next().unwrap_or_default();
    if let Some((_, page)) = OTHERS.iter().find(|(n, _)| *n == lower || *n == name)
        && args.trim().is_empty()
    {
        return Some(Instead::settings(page));
    }
    if matches!(name, "control" | "control.exe") {
        let a = args.trim().to_ascii_lowercase();
        if CONTROLS.contains(&a.as_str()) {
            return None;
        }
        if a.contains(".cpl") {
            let page = a.split(',').next().unwrap_or_default();
            return instead(page, "", is_dir);
        }
        let found = CONTROL_PAGES.iter().find(|(p, _)| a.starts_with(p));
        return Some(Instead::settings(found.map_or("system", |f| f.1)));
    }
    if matches!(name, "explorer" | "explorer.exe") && !args.trim().is_empty() {
        // "/select,"C:\x\y.txt"" or "C:\x"; with nothing after it, Explorer itself is wanted.
        let a = args.trim();
        let select = a.to_ascii_lowercase().starts_with("/select,");
        let path = if select { &a["/select,".len()..] } else { a };
        let path = path.trim().trim_matches('"');
        let dir = match select {
            true => Path::new(path).parent()?.to_string_lossy().into_owned(),
            false => path.to_string(),
        };
        return Some(Instead::files(&dir));
    }
    if lower == "shell:recyclebinfolder" || lower == "shell:recent" {
        return Some(Instead::files(program));
    }
    // "shell:", "https:" and the like are not folders, and not worth asking the disk about.
    let local = program.get(1..3) == Some(":\\") || program.starts_with("\\\\");
    (local && args.is_empty() && is_dir(program)).then(|| Instead::files(program))
}

/// The app Explorer's own entries in the list of apps stand for.
fn instead_of_app(id: &str) -> Option<Instead> {
    let id = id.to_ascii_lowercase();
    if id == "microsoft.windows.explorer" {
        return Some(Instead::files(""));
    }
    let settings =
        id.starts_with("windows.immersivecontrolpanel_") || id == "microsoft.windows.controlpanel";
    settings.then(|| Instead::settings("system"))
}

/// A program of CrowShell's, next to this one.
fn ours(exe: &str) -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join(exe);
    p.is_file().then_some(p)
}

/// What to open `program` with in place of Windows' own: `Ok(None)` is "as it is", an error
/// that it needs Explorer, which does not run.
fn resolve(i: Option<Instead>) -> crate::Result<Option<(String, String)>> {
    let Some(i) = i else {
        return Ok(None);
    };
    match ours(i.exe) {
        Some(p) => Ok(Some((p.to_string_lossy().into_owned(), i.args))),
        None if crate::session::explorer_running() => Ok(None),
        None => Err(crate::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "it needs Explorer, which does not run",
        )),
    }
}

/// As [`resolve`], for a program, file, folder or URI.
pub(crate) fn redirect(program: &str, args: &str) -> crate::Result<Option<(String, String)>> {
    resolve(instead(program, args, |p| Path::new(p).is_dir()))
}

/// As [`resolve`], for an app's AppUserModelID.
pub(crate) fn redirect_app(id: &str) -> crate::Result<Option<(String, String)>> {
    resolve(instead_of_app(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(program: &str, args: &str) -> Option<(&'static str, String)> {
        instead(program, args, |p| p == r"C:\" || p == r"C:\Users").map(|i| (i.exe, i.args))
    }

    fn page(program: &str) -> Option<String> {
        of(program, "").filter(|i| i.0 == SETTINGS).map(|i| i.1)
    }

    #[test]
    fn windows_settings_is_ours() {
        assert_eq!(page("ms-settings:").as_deref(), Some("system"));
        assert_eq!(page("ms-settings:sound").as_deref(), Some("sound"));
        assert_eq!(page("ms-settings:network-vpn").as_deref(), Some("vpn"));
        assert_eq!(
            page("ms-settings:network-status").as_deref(),
            Some("network")
        );
        assert_eq!(
            page("ms-settings:privacy-notifications").as_deref(),
            Some("notifications")
        );
        assert_eq!(page("ms-settings:anything").as_deref(), Some("system"));
        assert_eq!(page("MS-AvailableNetworks:").as_deref(), Some("wifi"));
        assert_eq!(page("control").as_deref(), Some("system"));
        assert_eq!(
            page(r"C:\Windows\System32\ncpa.cpl").as_deref(),
            Some("network")
        );
        assert_eq!(of("control.exe", "main.cpl"), None);
        assert_eq!(of("control", "keyboard"), None);
        let page_of = |args| of("control.exe", args).map(|i| i.1);
        assert_eq!(page_of("printers").as_deref(), Some("printers"));
        assert_eq!(page_of("ncpa.cpl,,1").as_deref(), Some("network"));
        assert_eq!(
            page_of("/name Microsoft.Anything").as_deref(),
            Some("system")
        );
        // Those that are windows of their own work without Explorer.
        assert_eq!(page("mmsys.cpl"), None);
    }

    #[test]
    fn folders_open_in_files() {
        assert_eq!(of(r"C:\Users", ""), Some((FILES, "\"C:\\Users\"".into())));
        assert_eq!(of(r"C:\", ""), Some((FILES, r#""C:\\""#.into())));
        assert_eq!(of(r"C:\a.txt", ""), None);
        assert_eq!(of("https://example.com/", ""), None);
        assert_eq!(
            of("explorer.exe", "/select,\"C:\\a\\b.txt\""),
            Some((FILES, "\"C:\\a\"".into()))
        );
        // Explorer itself is only started on purpose.
        assert_eq!(of("explorer.exe", ""), None);
        assert_eq!(
            instead_of_app("Microsoft.Windows.Explorer").map(|i| i.exe),
            Some(FILES)
        );
    }
}
