//! Programs Windows starts at sign-in: the `Run` registry keys and the Startup folders.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid> (`FOLDERID_Startup`,
//!   `FOLDERID_CommonStartup`)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regenumvaluew>
//!
//! Whether an entry is off is kept under `Explorer\StartupApproved`, in values Microsoft does
//! not document. Their first byte's lowest bit set means "off" (as Task Manager and Autoruns
//! show it); anything else counts as on. Turning one on or off writes what Task Manager does:
//! 2 or 3, and the time it was turned off. The entries themselves are never changed.

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
    RegEnumValueW, RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Location {
    /// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
    UserRun,
    /// `HKLM\Software\Microsoft\Windows\CurrentVersion\Run`
    MachineRun,
    /// `HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run` (32-bit programs)
    MachineRun32,
    /// The user's Startup folder.
    UserFolder,
    /// The Startup folder for all users.
    CommonFolder,
}

impl Location {
    pub fn label(self) -> &'static str {
        match self {
            Location::UserRun => "Registry (user)",
            Location::MachineRun => "Registry (machine)",
            Location::MachineRun32 => "Registry (machine, 32-bit)",
            Location::UserFolder => "Startup folder",
            Location::CommonFolder => "Startup folder (all users)",
        }
    }

    /// Applies to every user of the PC (rather than only the signed-in user).
    pub fn all_users(self) -> bool {
        matches!(
            self,
            Location::MachineRun | Location::MachineRun32 | Location::CommonFolder
        )
    }

    pub fn where_text(self) -> &'static str {
        match self {
            Location::UserRun => r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            Location::MachineRun => r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run",
            Location::MachineRun32 => {
                r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"
            }
            Location::UserFolder | Location::CommonFolder => "",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// The value name, or the file name without extension for folder entries.
    pub name: String,
    /// The command line (registry), or the file's full path (folder).
    pub command: String,
    pub location: Location,
    /// The program the command runs (or the file itself), when it can be told.
    pub program: Option<String>,
    /// Not turned off in Task Manager or Windows' Startup apps page.
    pub enabled: bool,
}

/// Every startup entry, user entries first.
pub fn list() -> Vec<Entry> {
    let mut out = Vec::new();
    let run = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let run32 = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    for (root, sub, loc) in [
        (HKEY_CURRENT_USER, run, Location::UserRun),
        (HKEY_LOCAL_MACHINE, run, Location::MachineRun),
        (HKEY_LOCAL_MACHINE, run32, Location::MachineRun32),
    ] {
        let off = turned_off(
            root,
            if loc == Location::MachineRun32 {
                "Run32"
            } else {
                "Run"
            },
        );
        for (name, command) in string_values(root, sub) {
            let program = program_of(&command);
            let enabled = !off.contains(&name.to_lowercase());
            out.push(Entry {
                name,
                command,
                location: loc,
                program,
                enabled,
            });
        }
    }
    for (k, loc) in [
        (crate::files::Known::Startup, Location::UserFolder),
        (crate::files::Known::CommonStartup, Location::CommonFolder),
    ] {
        let Some(dir) = crate::files::known_folder(k) else {
            continue;
        };
        let root = if loc == Location::UserFolder {
            HKEY_CURRENT_USER
        } else {
            HKEY_LOCAL_MACHINE
        };
        let off = turned_off(root, "StartupFolder");
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let path = e.path();
            if path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("desktop.ini"))
                || !path.is_file()
            {
                continue;
            }
            let full = path.to_string_lossy().into_owned();
            let file = e.file_name().to_string_lossy().to_lowercase();
            out.push(Entry {
                name: path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                command: full.clone(),
                location: loc,
                program: Some(full),
                enabled: !off.contains(&file),
            });
        }
    }
    out
}

/// The entries (lowercase value names) of a `StartupApproved` key that are turned off.
fn turned_off(root: HKEY, sub: &str) -> Vec<String> {
    let path = format!(r"{APPROVED}\{sub}");
    let mut off = Vec::new();
    values(root, &path, |name, _, data| {
        if is_off(data) {
            off.push(name.to_lowercase());
        }
    });
    off
}

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// Turns an entry on or off. Those for all users need an administrator.
pub fn set_enabled(e: &Entry, on: bool) -> crate::Result<()> {
    let root = match e.location.all_users() {
        true => HKEY_LOCAL_MACHINE,
        false => HKEY_CURRENT_USER,
    };
    let (key, name) = match e.location {
        Location::UserRun | Location::MachineRun => ("Run", e.name.clone()),
        Location::MachineRun32 => ("Run32", e.name.clone()),
        Location::UserFolder | Location::CommonFolder => {
            let file = std::path::Path::new(&e.command).file_name();
            let file = file.ok_or_else(crate::Error::empty)?;
            ("StartupFolder", file.to_string_lossy().into_owned())
        }
    };
    // SAFETY: a plain query.
    let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    let data = approval(on, [now.dwLowDateTime, now.dwHighDateTime]);
    crate::userreg::set_binary(root, &format!(r"{APPROVED}\{key}"), &name, &data)
}

/// Where Windows keeps whether Store apps start at sign-in. Not documented; Windows' own page
/// reads and writes it. The numbers are those of `StartupTaskState`:
/// <https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.startuptaskstate>
const STORE: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

/// Something a Store app may start at sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreTask {
    /// The app ([`crate::packages::App::family`]).
    pub family: String,
    pub task: String,
    pub enabled: bool,
    /// An administrator's policy decides.
    pub fixed: bool,
}

pub fn store_tasks() -> Vec<StoreTask> {
    use crate::registry::{Key, Root, keys, value};
    let root = Key::new(Root::CurrentUser, STORE);
    let mut out = Vec::new();
    for family in keys(&root).unwrap_or_default().iter().filter(|k| k.keys) {
        let app = root.child(&family.name);
        for task in keys(&app).unwrap_or_default() {
            let state = value(&app.child(&task.name), "State").ok().flatten();
            if let Some(n) = state.and_then(|v| v.number()) {
                out.push(StoreTask {
                    family: family.name.clone(),
                    task: task.name,
                    enabled: n == 2 || n == 4,
                    fixed: n >= 3,
                });
            }
        }
    }
    out
}

/// Turns one on or off, as Windows' own page does.
pub fn set_store_task(t: &StoreTask, on: bool) -> crate::Result<()> {
    let key = format!(r"{STORE}\{}\{}", t.family, t.task);
    crate::userreg::set_dword(&key, "State", if on { 2 } else { 1 })?;
    match on {
        true => crate::userreg::set_dword(&key, "UserEnabledStartupOnce", 1),
        false => Ok(()),
    }
}

/// The value Task Manager writes.
fn approval(on: bool, now: [u32; 2]) -> [u8; 12] {
    let mut v = [0u8; 12];
    v[0] = if on { 2 } else { 3 };
    if !on {
        v[4..8].copy_from_slice(&now[0].to_le_bytes());
        v[8..].copy_from_slice(&now[1].to_le_bytes());
    }
    v
}

/// Whether a `StartupApproved` value means "off".
fn is_off(data: &[u8]) -> bool {
    data.first().is_some_and(|b| b & 1 == 1)
}

/// The `REG_SZ` and `REG_EXPAND_SZ` values of a key (expanded), in registry order.
pub(crate) fn string_values(root: HKEY, sub: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    values(root, sub, |name, kind, data| {
        if kind != REG_SZ.0 && kind != REG_EXPAND_SZ.0 {
            return;
        }
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let mut value = String::from_utf16_lossy(&units);
        while value.ends_with('\0') {
            value.pop();
        }
        if kind == REG_EXPAND_SZ.0 {
            value = expand_env(&value);
        }
        out.push((name.to_string(), value));
    });
    out
}

/// Calls `f` with the name, type and data of each value of a key, in registry order.
pub(crate) fn values(root: HKEY, sub: &str, mut f: impl FnMut(&str, u32, &[u8])) {
    let mut key = HKEY::default();
    let w = crate::wide(sub);
    // SAFETY: well-known root, NUL-terminated subkey; the key is closed below.
    if unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) } != ERROR_SUCCESS
    {
        return;
    }
    let mut name = vec![0u16; 16384];
    let mut data = vec![0u8; 32768];
    for i in 0.. {
        let mut name_len = name.len() as u32;
        let mut data_len = data.len() as u32;
        let mut kind = 0u32;
        // SAFETY: both buffers hold the lengths passed; the reserved pointer is unused.
        let r = unsafe {
            RegEnumValueW(
                key,
                i,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        match r {
            ERROR_SUCCESS => {}
            ERROR_MORE_DATA => continue, // too long for the buffers
            // Also when the key is deleted meanwhile, which it goes on saying for ever.
            _ => break,
        }
        let text = String::from_utf16_lossy(&name[..name_len as usize]);
        f(&text, kind, &data[..(data_len as usize).min(data.len())]);
    }
    // SAFETY: closes the key opened above.
    let _ = unsafe { RegCloseKey(key) };
}

/// Replaces `%NAME%` with environment variables (unknown names are left as they are).
pub fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        match after.find('%') {
            Some(b) => {
                let name = &after[..b];
                match std::env::var(name) {
                    Ok(v) if !name.is_empty() => out.push_str(&v),
                    _ => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[b + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The program a command line runs: the quoted first token, or everything up to `.exe`, or
/// the first word. `None` when nothing that looks like a path is found.
pub fn program_of(command: &str) -> Option<String> {
    let c = expand_env(command.trim());
    let p = if let Some(rest) = c.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").to_string()
    } else if let Some(i) = c.to_ascii_lowercase().find(".exe") {
        c[..i + 4].to_string()
    } else {
        c.split_whitespace().next().unwrap_or("").to_string()
    };
    (!p.is_empty()).then_some(p)
}

const USER_RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The command of this user's `Run` entry `name`, if there is one.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-reggetvaluew>
pub fn user_run(name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let key = crate::wide(USER_RUN);
    let value = crate::wide(name);
    let mut buf = vec![0u16; 2048];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes; the value is read as a string.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Adds (`Some(command)`) or removes (`None`) this user's `Run` entry `name`: what Windows
/// starts when this user signs in. Only the current user's key is touched.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regsetkeyvaluew>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regdeletekeyvaluew>
pub fn set_user_run(name: &str, command: Option<&str>) -> crate::Result<()> {
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegSetKeyValueW};
    let key = crate::wide(USER_RUN);
    let value = crate::wide(name);
    let r = match command {
        Some(cmd) => {
            let data = crate::wide(cmd);
            // SAFETY: NUL-terminated names; `data` is a NUL-terminated UTF-16 string of the
            // byte length passed.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key.as_ptr()),
                    PCWSTR(value.as_ptr()),
                    REG_SZ.0,
                    Some(data.as_ptr().cast()),
                    (data.len() * 2) as u32,
                )
            }
        }
        None => {
            // SAFETY: NUL-terminated names.
            let r = unsafe {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key.as_ptr()),
                    PCWSTR(value.as_ptr()),
                )
            };
            if r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                ERROR_SUCCESS
            } else {
                r
            }
        }
    };
    r.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_off_switch() {
        assert!(is_off(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(!is_off(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!is_off(&[6, 0, 0, 0]));
        assert!(!is_off(&[]));
        assert!(is_off(&approval(false, [1, 2])) && !is_off(&approval(true, [1, 2])));
    }

    #[test]
    fn finds_the_program_in_a_command() {
        assert_eq!(
            program_of(r#""C:\Program Files\App\app.exe" --min"#).as_deref(),
            Some(r"C:\Program Files\App\app.exe")
        );
        assert_eq!(
            program_of(r"C:\Program Files\App\app.exe /background").as_deref(),
            Some(r"C:\Program Files\App\app.exe")
        );
        assert_eq!(
            program_of("rundll32 x.dll,Run").as_deref(),
            Some("rundll32")
        );
        assert_eq!(program_of("  ").as_deref(), None);
    }

    #[test]
    fn expands_environment_variables() {
        let windir = std::env::var("windir").unwrap();
        assert_eq!(expand_env(r"%windir%\x"), format!(r"{windir}\x"));
        assert_eq!(expand_env("100% sure"), "100% sure");
        assert_eq!(expand_env("%NO_SUCH_VAR_123%"), "%NO_SUCH_VAR_123%");
    }

    #[test]
    fn lists_without_failing() {
        let all = list();
        assert!(
            all.iter()
                .all(|e| !e.name.is_empty() || !e.command.is_empty())
        );
    }
}
