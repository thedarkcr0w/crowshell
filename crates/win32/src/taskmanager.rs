//! Task Manager's place: what Windows starts when it is asked for Task Manager, which is also
//! what Ctrl+Alt+Del's button and Ctrl+Shift+Esc do where no program hears the keys. Windows
//! lets a program be named that is started in place of another, the way Process Explorer
//! ("Replace Task Manager") does it: the `Debugger` value of "Image File Execution Options".
//! It counts for everybody on the PC, and only an administrator can write it.
//!
//! Only for a user who switched it on in Settings. What is started is a copy of Tasks in
//! Program Files, where programs without an administrator's rights can't put another: Windows
//! may start it with such rights. The copy stays when CrowShell is removed for a user, so that
//! Ctrl+Alt+Del always has something to show; Shift held meanwhile is Windows' own.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/enable-silent-process-exit-monitoring>
//!   (Image File Execution Options)
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-server-2003/cc778898(v=ws.10)>
//! - <https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags>
//!   (`DEBUG_ONLY_THIS_PROCESS`: a program that is debugged already gets no other debugger)

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, E_FAIL};
use windows::Win32::System::Diagnostics::Debug::{
    DebugActiveProcessStop, DebugSetProcessKillOnExit,
};
use windows::Win32::System::Threading::{
    CreateProcessW, DEBUG_ONLY_THIS_PROCESS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::registry::{self, Key, Kind, Root, Value};

const OPTIONS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
const DEBUGGER: &str = "Debugger";
const TASKS: &str = "crowshell-tasks.exe";
/// What Tasks is told; Task Manager's path and what it was told come after it.
pub const FLAG: &str = "--for-task-manager";

/// Who has Task Manager's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Windows,
    Tasks,
    /// Another program, by its command.
    Other(String),
}

fn key() -> Key {
    Key::new(Root::LocalMachine, &format!(r"{OPTIONS}\taskmgr.exe"))
}

fn command(tasks: &Path) -> String {
    format!("\"{}\" {FLAG}", tasks.display())
}

/// (Pure; unit tested.)
fn holder_of(command: Option<&str>) -> Holder {
    match command.map(str::trim) {
        None | Some("") => Holder::Windows,
        Some(c) if c.to_lowercase().contains(TASKS) && c.contains(FLAG) => Holder::Tasks,
        Some(c) => Holder::Other(c.to_string()),
    }
}

/// Who has it now.
pub fn holder() -> Holder {
    let v = registry::value(&key(), DEBUGGER).ok().flatten();
    holder_of(v.map(|v| v.text()).as_deref())
}

/// Where the copy of Tasks is.
fn place() -> Option<PathBuf> {
    let dir = crate::files::known_folder(crate::files::Known::ProgramFiles)?;
    Some(PathBuf::from(dir).join("CrowShell").join(TASKS))
}

/// This program is that copy, which Windows may start with an administrator's rights without
/// asking: what any program can write (the environment) must not make it write anywhere.
pub(crate) fn standing_in() -> bool {
    let me = std::env::current_exe().ok();
    me.is_some() && me == place()
}

/// The copy is another version than the Tasks at `from`.
pub fn outdated(from: &Path) -> bool {
    let read = |p: &Path| std::fs::read(p).ok();
    match place() {
        Some(p) => read(&p) != read(from),
        None => false,
    }
}

/// Gives Tasks (the program at `from`) the place. Needs an administrator.
pub fn take(from: &Path) -> Result<(), String> {
    if let Holder::Other(c) = holder() {
        return Err(format!("Another program has Task Manager's place: {c}"));
    }
    let to = place().ok_or("Windows doesn't say where programs are kept")?;
    let dir = to
        .parent()
        .ok_or("Windows doesn't say where programs are kept")?;
    let io = |e: std::io::Error| format!("Tasks can't be copied: {e}");
    std::fs::create_dir_all(dir).map_err(io)?;
    let new = to.with_extension("new");
    std::fs::copy(from, &new).map_err(io)?;
    // It may run just now: a program that runs can get another name, but not go.
    let old = to.with_extension(format!("old-{}", std::process::id()));
    if to.exists() {
        std::fs::rename(&to, &old).map_err(io)?;
    }
    std::fs::rename(&new, &to).map_err(io)?;
    let _ = std::fs::remove_file(&old);
    let wrong = |e: crate::Error| e.message().to_string();
    let k = key();
    if registry::values(&k).is_err() {
        registry::create_key(&k).map_err(wrong)?;
    }
    let v = Value::parse(DEBUGGER, Kind::Text, &command(&to))?;
    registry::set(&k, &v).map_err(wrong)
}

/// Gives it back to Windows. Needs an administrator.
pub fn give_back() -> Result<(), String> {
    if holder() != Holder::Tasks {
        return Ok(());
    }
    let wrong = |e: crate::Error| e.message().to_string();
    let k = key();
    registry::delete_value(&k, DEBUGGER).map_err(wrong)?;
    // Nothing else is in it: it goes as well, as before.
    let empty = registry::values(&k).is_ok_and(|v| v.is_empty())
        && registry::keys(&k).is_ok_and(|v| v.is_empty());
    if empty {
        let _ = registry::delete_key(&k);
    }
    if let Some(p) = place() {
        let _ = std::fs::remove_file(&p);
        if let Some(dir) = p.parent() {
            let _ = std::fs::remove_dir(dir); // only when nothing is in it
        }
    }
    Ok(())
}

/// Starts Windows' own Task Manager, whoever has its place. It wants an administrator where
/// the user is one; then this must be elevated.
pub fn open_windows_own() -> crate::Result<()> {
    let exe = crate::elevated::system32("Taskmgr.exe");
    let file = crate::wide(&exe);
    let mut line = crate::wide(&format!("\"{exe}\""));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut p = PROCESS_INFORMATION::default();
    // SAFETY: NUL-terminated texts that outlive the call, the command line writable; no
    // handles are inherited. This process becomes its debugger only to let go of it again at
    // once: it isn't to end with this one.
    unsafe {
        CreateProcessW(
            PCWSTR(file.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            DEBUG_ONLY_THIS_PROCESS,
            None,
            PCWSTR::null(),
            &startup,
            &mut p,
        )?;
        let free =
            DebugSetProcessKillOnExit(false).and_then(|()| DebugActiveProcessStop(p.dwProcessId));
        let _ = CloseHandle(p.hThread);
        let _ = CloseHandle(p.hProcess);
        free.map_err(|e| crate::Error::new(E_FAIL, e.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_has_the_place() {
        assert_eq!(holder_of(None), Holder::Windows);
        assert_eq!(holder_of(Some(" ")), Holder::Windows);
        let ours = command(Path::new(r"C:\Program Files\CrowShell\crowshell-tasks.exe"));
        assert_eq!(holder_of(Some(&ours)), Holder::Tasks);
        let other = r#""C:\SysInternals\procexp64.exe""#;
        assert_eq!(holder_of(Some(other)), Holder::Other(other.into()));
    }

    /// Reads only.
    #[test]
    fn it_can_be_asked() {
        println!("{:?}, at {:?}", holder(), place());
    }
}
