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
            out.push(Program {
                key: k.clone(),
                scope,
                name,
                publisher: s("Publisher").unwrap_or_default(),
                version,
                size: d("EstimatedSize").map(|kb| kb as u64 * 1024),
                install_date: s("InstallDate").filter(|d| d.len() == 8),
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
    let cmd = p
        .uninstall
        .as_deref()
        .ok_or_else(|| crate::Error::new(windows::Win32::Foundation::E_FAIL, "no uninstaller"))?;
    let cmd = crate::startup::expand_env(cmd.trim());
    let (program, args) = split_command(&cmd);
    crate::shell::run(&program, &args)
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
    fn lists_programs() {
        let all = list();
        assert!(!all.is_empty());
        assert!(all.iter().all(|p| !p.name.is_empty()));
    }
}
