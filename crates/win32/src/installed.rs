//! Installed programs, from the Uninstall registry keys that Settings > Apps and Programs and
//! Features read (machine, machine 32-bit, and the user's).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/msi/uninstall-registry-key>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regenumkeyexw>
//!
//! System components, updates and entries without a name are skipped, as Windows does.
//! Store (packaged) apps are not listed here.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW,
    RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::sysinfo::{reg_dword, reg_string};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Machine,
    Machine32,
    User,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Machine => "All users",
            Scope::Machine32 => "All users (32-bit)",
            Scope::User => "This user",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    /// Registry key name (product code or name), unique within its scope.
    pub key: String,
    pub scope: Scope,
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// Size the installer recorded, bytes (not measured on disk).
    pub size: Option<u64>,
    /// `YYYYMMDD`, as recorded.
    pub install_date: Option<String>,
    pub location: Option<String>,
    /// The icon file (`DisplayIcon`, without its index).
    pub icon: Option<String>,
    pub uninstall: Option<String>,
    /// The publisher allows no removal from Settings (`NoRemove`).
    pub no_remove: bool,
    /// What changes it: its own command, or Windows Installer's.
    pub modify: Option<String>,
    /// Windows Installer put it there, and can repair it.
    pub repair: Option<String>,
}

/// What Windows Installer is told to change or repair the product `key`, which names it:
/// the commands, as far as the publisher allows them.
/// <https://learn.microsoft.com/en-us/windows/win32/msi/command-line-options>
fn installer(key: &str, msi: bool, no_modify: bool, no_repair: bool) -> [Option<String>; 2] {
    let product = key.len() == 38 && key.starts_with('{') && key.ends_with('}');
    let exe = crate::elevated::system32("msiexec.exe");
    let command =
        |not: bool, what: &str| (msi && product && !not).then(|| format!("\"{exe}\" {what}{key}"));
    [command(no_modify, "/I"), command(no_repair, "/f")]
}

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

pub(crate) fn subkeys(root: HKEY, sub: &str) -> Vec<String> {
    let mut key = HKEY::default();
    let w = crate::wide(sub);
    // SAFETY: well-known root, NUL-terminated subkey; closed below.
    if unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) } != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` units; class and time are not requested.
        let r = unsafe {
            RegEnumKeyExW(
                key,
                i,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if r != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&name[..len as usize]));
    }
    // SAFETY: closes the key opened above.
    let _ = unsafe { RegCloseKey(key) };
    out
}

/// WSL distributions registered for this user, by name (`DistributionName` under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss\{guid}`), read only. Empty when WSL
/// has none.
/// <https://learn.microsoft.com/en-us/windows/wsl/basic-commands>
pub fn wsl_distributions() -> Vec<String> {
    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let mut v: Vec<String> = subkeys(HKEY_CURRENT_USER, LXSS)
        .into_iter()
        .filter_map(|k| {
            crate::sysinfo::reg_string(
                HKEY_CURRENT_USER,
                &format!(r"{LXSS}\{k}"),
                "DistributionName",
            )
        })
        .filter(|n| !n.is_empty() && !n.starts_with("docker-desktop"))
        .collect();
    v.sort();
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShellKind {
    PowerShell,
    Prompt,
    Linux,
}

/// A program one types commands into.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shell {
    pub name: String,
    pub command: String,
    pub kind: ShellKind,
}

/// PowerShell 7 (where installed), Windows PowerShell, Command Prompt, Git Bash (where Git
/// for Windows is installed) and each WSL distribution.
pub fn shells() -> Vec<Shell> {
    use std::path::PathBuf;
    let shell = |name: &str, command: String, kind| Shell {
        name: name.into(),
        command,
        kind,
    };
    let mut v = Vec::new();
    let pwsh = std::env::var_os("PATH")
        .and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("pwsh.exe"))
                .find(|f| f.is_file())
        })
        .or_else(|| {
            let f = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
            f.is_file().then_some(f)
        });
    if let Some(p) = pwsh {
        let command = format!("\"{}\" -NoLogo", p.display());
        v.push(shell("PowerShell", command, ShellKind::PowerShell));
    }
    let command = "powershell.exe -NoLogo".to_string();
    v.push(shell("Windows PowerShell", command, ShellKind::PowerShell));
    v.push(shell("Command Prompt", "cmd.exe".into(), ShellKind::Prompt));
    // Git for Windows: its bash, as a login shell (so its profile and prompt load).
    let git_bash = ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|base| {
            let base = PathBuf::from(base);
            [
                base.join(r"Git\bin\bash.exe"),
                base.join(r"Programs\Git\bin\bash.exe"),
            ]
        })
        .find(|p| p.is_file());
    if let Some(bash) = git_bash {
        let command = format!("\"{}\" --login -i", bash.display());
        v.push(shell("Git Bash", command, ShellKind::Linux));
    }
    for d in wsl_distributions() {
        let command = format!("wsl.exe -d \"{d}\"");
        v.push(shell(&d, command, ShellKind::Linux));
    }
    v
}

/// The file part of a `DisplayIcon` value (`"C:\x\app.exe",0` -> `C:\x\app.exe`).
fn icon_file(v: &str) -> Option<String> {
    let v = v.trim();
    let v = match v.rfind(',') {
        Some(i) if v[i + 1..].trim().parse::<i32>().is_ok() => &v[..i],
        _ => v,
    };
    let v = v.trim().trim_matches('"').trim();
    (!v.is_empty()).then(|| crate::startup::expand_env(v))
}

/// Every installed program, sorted by name; the same product listed in two scopes is shown
/// once.
pub fn list() -> Vec<Program> {
    let mut out: Vec<Program> = Vec::new();
    for (root, base, scope) in [
        (HKEY_LOCAL_MACHINE, UNINSTALL, Scope::Machine),
        (HKEY_LOCAL_MACHINE, UNINSTALL32, Scope::Machine32),
        (HKEY_CURRENT_USER, UNINSTALL, Scope::User),
    ] {
        for k in subkeys(root, base) {
            let sub = format!(r"{base}\{k}");
            let s = |n: &str| reg_string(root, &sub, n);
            let d = |n: &str| reg_dword(root, &sub, n);
            let Some(name) = s("DisplayName") else {
                continue;
            };
            if d("SystemComponent") == Some(1)
                || s("ParentKeyName").is_some()
                || s("ReleaseType").is_some_and(|t| {
                    let t = t.to_lowercase();
                    t.contains("update") || t.contains("hotfix")
                })
            {
                continue;
            }
            let version = s("DisplayVersion").unwrap_or_default();
            if out.iter().any(|p| p.name == name && p.version == version) {
                continue;
            }
            let msi = d("WindowsInstaller") == Some(1);
            let no_modify = d("NoModify") == Some(1);
            let [change, repair] = installer(&k, msi, no_modify, d("NoRepair") == Some(1));
            out.push(Program {
                modify: s("ModifyPath")
                    .filter(|m| !no_modify && !m.trim().is_empty())
                    .or(change),
                repair,
                key: k.clone(),
                scope,
                name,
                publisher: s("Publisher").unwrap_or_default(),
                version,
                size: d("EstimatedSize").map(|kb| kb as u64 * 1024),
                install_date: s("InstallDate").filter(|d| is_date(d)),
                location: s("InstallLocation").map(|l| l.trim_matches('"').to_string()),
                icon: s("DisplayIcon").and_then(|v| icon_file(&v)),
                uninstall: s("UninstallString"),
                no_remove: d("NoRemove") == Some(1),
            });
        }
    }
    out.sort_by_cached_key(|p| p.name.to_lowercase());
    out
}

/// Starts the program's own uninstaller (it asks for confirmation and elevation itself).
pub fn uninstall(p: &Program) -> crate::Result<()> {
    start(p.uninstall.as_deref())
}

/// Starts what changes the program: which parts of it are installed.
pub fn modify(p: &Program) -> crate::Result<()> {
    start(p.modify.as_deref())
}

pub fn repair(p: &Program) -> crate::Result<()> {
    start(p.repair.as_deref())
}

fn start(cmd: Option<&str>) -> crate::Result<()> {
    let cmd =
        cmd.ok_or_else(|| crate::Error::new(windows::Win32::Foundation::E_FAIL, "no uninstaller"))?;
    let cmd = crate::startup::expand_env(cmd.trim());
    let (program, args) = split_command(&cmd);
    crate::shell::run(&program, &args)
}

/// Whether what an installer wrote is a date, as it should be: YYYYMMDD. Some write others.
fn is_date(d: &str) -> bool {
    d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())
}

/// Splits a command line into the program and the rest.
pub fn split_command(cmd: &str) -> (String, String) {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        match rest.find('"') {
            Some(i) => (rest[..i].to_string(), rest[i + 1..].trim().to_string()),
            None => (rest.to_string(), String::new()),
        }
    } else if let Some(i) = cmd.to_ascii_lowercase().find(".exe") {
        (cmd[..i + 4].to_string(), cmd[i + 4..].trim().to_string())
    } else {
        match cmd.split_once(' ') {
            Some((a, b)) => (a.to_string(), b.trim().to_string()),
            None => (cmd.to_string(), String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_of_installers() {
        assert!(is_date("20261210"));
        // As long in bytes, and cut in the middle of a letter where it is shown.
        for odd in [
            "",
            "3/5/2026",
            "10 d\u{E9}c.",
            "\u{FF12}\u{FF10}26",
            "2026121",
        ] {
            assert!(!is_date(odd), "{odd}");
        }
    }

    #[test]
    fn splits_commands_and_icon_values() {
        assert_eq!(
            split_command(r#""C:\Program Files\X\unins000.exe" /SILENT"#),
            (r"C:\Program Files\X\unins000.exe".into(), "/SILENT".into())
        );
        assert_eq!(
            split_command("MsiExec.exe /X{1234}"),
            ("MsiExec.exe".into(), "/X{1234}".into())
        );
        assert_eq!(
            icon_file(r#""C:\a\b.exe",0"#).as_deref(),
            Some(r"C:\a\b.exe")
        );
        assert_eq!(icon_file(r"C:\a\b.ico").as_deref(), Some(r"C:\a\b.ico"));
    }

    #[test]
    fn installer_products_can_be_repaired() {
        let key = "{26A24AE4-039D-4CA4-87B4-2F83218025F0}";
        let [change, repair] = installer(key, true, true, false);
        assert_eq!(change, None);
        assert!(repair.unwrap().ends_with(&format!("msiexec.exe\" /f{key}")));
        assert_eq!(installer("7-Zip", true, false, false), [None, None]);
        assert_eq!(installer(key, false, false, false), [None, None]);
    }

    #[test]
    fn lists_programs() {
        let all = list();
        assert!(!all.is_empty());
        assert!(all.iter().all(|p| !p.name.is_empty()));
    }
}
