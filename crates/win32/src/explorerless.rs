//! What only works while Explorer runs, and what CrowShell opens instead. Windows' Settings,
//! Control Panel and folder windows belong to `explorer.exe`: without it, opening one does
//! nothing, or starts Explorer, which then takes the desktop back. [`crate::shell::open`] and
//! its like ask here first, so no link anywhere can do that: folders open in Files, Windows'
//! Settings in CrowShell's. Only [`crate::shell::start_explorer`] starts Explorer.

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

/// What to run instead of `program` with `args`, when it is Explorer's. `is_dir` asks the
/// disk; `resolve` tells where a shortcut points or a shell folder is. (Pure otherwise; unit
/// tested.)
fn find(
    program: &str,
    args: &str,
    is_dir: &dyn Fn(&str) -> bool,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> Option<Instead> {
    if let Some((exe, args)) = crate::instead::ours(program, args) {
        return Some(Instead { exe, args });
    }
    // A shortcut to one of them.
    if program.to_ascii_lowercase().ends_with(".lnk")
        && let Some((exe, args)) = resolve(program).and_then(|to| crate::instead::ours(&to, args))
    {
        return Some(Instead { exe, args });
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

/// The program and command line to run in place of `program` with `args`: `None` is "as it
/// is"; an error, that only Explorer could, which does not run.
pub(crate) fn instead(program: &str, args: &str) -> crate::Result<Option<(String, String)>> {
    let resolve = |p: &str| {
        if p.to_ascii_lowercase().ends_with(".lnk") {
            let to = crate::files::link_target(Path::new(p))?;
            Some(to.to_string_lossy().into_owned())
        } else {
            folder_path(p)
        }
    };
    if let Some(t) = crate::handoff::instead(program, args) {
        return Ok(Some(t));
    }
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
}
