//! What Windows has for developers: developer mode, long paths, `sudo`, the terminal that
//! console programs open in, and which scripts PowerShell runs.
//!
//! - <https://learn.microsoft.com/en-us/windows/advanced-settings/developer-mode>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation>
//! - <https://learn.microsoft.com/en-us/windows/advanced-settings/sudo/>
//! - <https://learn.microsoft.com/en-us/windows/terminal/customize-settings/startup#default-terminal-application>
//! - <https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies>

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use crate::registry::{self, Key, Kind, Root, Value};
use crate::sysinfo::{reg_dword, reg_string};
use crate::userreg;

const UNLOCK: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock";
const FILE_SYSTEM: &str = r"SYSTEM\CurrentControlSet\Control\FileSystem";
const SUDO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Sudo";
const CONSOLE: &str = r"Console\%%Startup";
const SCRIPTS: &str = r"Software\Microsoft\PowerShell\1\ShellIds\Microsoft.PowerShell";

/// Apps from anywhere can be installed, and links made without an administrator.
pub fn developer_mode() -> bool {
    reg_dword(
        HKEY_LOCAL_MACHINE,
        UNLOCK,
        "AllowDevelopmentWithoutDevLicense",
    ) == Some(1)
}

/// Paths may be longer than 260 characters, for programs that know of it.
pub fn long_paths() -> bool {
    reg_dword(HKEY_LOCAL_MACHINE, FILE_SYSTEM, "LongPathsEnabled") == Some(1)
}

fn set(path: &str, name: &str, on: bool) -> crate::Result<()> {
    let key = Key::new(Root::LocalMachine, path);
    let v = Value::parse(name, Kind::Number, if on { "1" } else { "0" });
    let v = v.map_err(|_| crate::Error::empty())?;
    registry::create_key(&key)?;
    registry::set(&key, &v)
}

/// Needs an administrator.
pub fn set_developer_mode(on: bool) -> crate::Result<()> {
    set(UNLOCK, "AllowDevelopmentWithoutDevLicense", on)
}

/// Needs an administrator.
pub fn set_long_paths(on: bool) -> crate::Result<()> {
    set(FILE_SYSTEM, "LongPathsEnabled", on)
}

/// How `sudo` runs a command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sudo {
    Off,
    /// In a new window.
    Window,
    /// In the same one, which then takes nothing that is typed.
    NoInput,
    /// In the same one.
    Inline,
}

impl Sudo {
    pub const ALL: [(Sudo, &'static str); 4] = [
        (Sudo::Off, "Off"),
        (Sudo::Window, "New window"),
        (Sudo::NoInput, "Without input"),
        (Sudo::Inline, "Inline"),
    ];

    /// What `sudo config --enable` calls it.
    pub fn word(self) -> &'static str {
        match self {
            Sudo::Off => "disable",
            Sudo::Window => "forceNewWindow",
            Sudo::NoInput => "disableInput",
            Sudo::Inline => "normal",
        }
    }
}

/// `None`: this Windows has no `sudo`.
pub fn sudo() -> Option<Sudo> {
    std::path::Path::new(&crate::elevated::system32("sudo.exe"))
        .is_file()
        .then(|| match reg_dword(HKEY_LOCAL_MACHINE, SUDO, "Enabled") {
            Some(1) => Sudo::Window,
            Some(2) => Sudo::NoInput,
            Some(3) => Sudo::Inline,
            _ => Sudo::Off,
        })
}

/// What console programs open in, when they are not started in a terminal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Console {
    Windows,
    /// Windows' old console window.
    Old,
    /// Windows Terminal.
    Terminal,
    /// Another one, which put itself there.
    Other,
}

impl Console {
    /// The classes of the console and the terminal.
    fn classes(self) -> Option<(&'static str, &'static str)> {
        const NONE: &str = "{00000000-0000-0000-0000-000000000000}";
        const OLD: &str = "{B23D10C0-E52E-411E-9D5B-C09FDF709C7D}";
        Some(match self {
            Console::Windows => (NONE, NONE),
            Console::Old => (OLD, OLD),
            Console::Terminal => (
                "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}",
                "{E12CFF52-A866-4C77-9A90-F570A7AA2C6B}",
            ),
            Console::Other => return None,
        })
    }

    pub fn now() -> Self {
        let Some(is) = reg_string(HKEY_CURRENT_USER, CONSOLE, "DelegationTerminal") else {
            return Console::Windows;
        };
        [Console::Windows, Console::Old, Console::Terminal]
            .into_iter()
            .find(|c| {
                c.classes()
                    .is_some_and(|(_, t)| t.eq_ignore_ascii_case(&is))
            })
            .unwrap_or(Console::Other)
    }

    /// Writes what Windows' Settings and Windows Terminal's write.
    pub fn set(self) -> crate::Result<()> {
        let Some((console, terminal)) = self.classes() else {
            return Ok(());
        };
        userreg::set_text(CONSOLE, "DelegationConsole", console)?;
        userreg::set_text(CONSOLE, "DelegationTerminal", terminal)
    }

    /// Windows Terminal is installed for this user.
    pub fn has_terminal() -> bool {
        std::env::var_os("LOCALAPPDATA").is_some_and(|d| {
            // A name of an app's has no file behind it: only its metadata can be read.
            let p = std::path::PathBuf::from(d).join(r"Microsoft\WindowsApps\wt.exe");
            std::fs::symlink_metadata(p).is_ok()
        })
    }
}

/// Which scripts PowerShell runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scripts {
    /// None: only what is typed.
    None,
    /// The user's own, and signed ones.
    Own,
    /// Any.
    All,
    /// Some of Microsoft's other words.
    Other,
}

/// (Pure; unit tested.)
fn scripts_of(word: &str) -> Scripts {
    match word.to_ascii_lowercase().as_str() {
        "" | "restricted" | "undefined" | "default" => Scripts::None,
        "remotesigned" => Scripts::Own,
        "unrestricted" | "bypass" => Scripts::All,
        _ => Scripts::Other,
    }
}

/// Windows PowerShell's, for this user. (PowerShell 7 keeps its own in its folder.)
pub fn scripts() -> Scripts {
    const POLICY: &str = r"Software\Policies\Microsoft\Windows\PowerShell";
    let get = |root, key| reg_string(root, key, "ExecutionPolicy");
    let word = get(HKEY_LOCAL_MACHINE, POLICY)
        .or_else(|| get(HKEY_CURRENT_USER, SCRIPTS))
        .or_else(|| get(HKEY_LOCAL_MACHINE, SCRIPTS));
    scripts_of(&word.unwrap_or_default())
}

/// For this user: the user's own scripts run, or none.
pub fn allow_scripts(yes: bool) -> crate::Result<()> {
    let word = if yes { "RemoteSigned" } else { "Restricted" };
    userreg::set_text(SCRIPTS, "ExecutionPolicy", word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_scripts() {
        assert_eq!(scripts_of("RemoteSigned"), Scripts::Own);
        assert_eq!(scripts_of(""), Scripts::None);
        assert_eq!(scripts_of("AllSigned"), Scripts::Other);
    }

    #[test]
    fn reads_this_pc() {
        let _ = (developer_mode(), long_paths(), sudo(), scripts());
        let _ = (Console::now(), Console::has_terminal());
        assert!(Console::Other.classes().is_none());
    }
}
