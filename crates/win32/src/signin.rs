//! How CrowShell starts when this user signs in (ADR-0006):
//!
//! - [`How::Run`]: this user's `Run` key. Explorer starts it, some seconds after its own
//!   desktop is there, after the programs that are before it.
//! - [`How::Task`]: a scheduled task at sign-in, at the priority of ordinary programs. It
//!   starts beside Explorer, while Windows still shows its welcome.
//! - [`How::Shell`]: CrowShell is what Windows starts in place of Explorer, for this user
//!   only. Nothing here changes anything for other users, or Windows' policies.
//!
//! Which one is the user's choice, made in Settings; nothing else writes any of it, except
//! that a CrowShell which can't start gives the place back to Explorer ([`give_back`]).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys>
//! - <https://learn.microsoft.com/en-us/windows/win32/taskschd/task-scheduler-schema>
//! - <https://learn.microsoft.com/en-us/windows/win32/secauthn/winlogon-registry-entries>
//!   (`Shell`)
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/embedded/ms838576(v=winembedded.5)>
//!   ("Different shells for different users": the value under `HKEY_CURRENT_USER`)

use std::path::{Path, PathBuf};

use crate::registry::{self, Key, Kind, Root, Value};
use crate::{startup, taskbar, tasksched};

/// The name of the entry in the `Run` key, and of the task.
pub const NAME: &str = "CrowShell";
const WINLOGON: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const SHELL: &str = "Shell";
const DOCK: &str = "crowshell.exe";
/// The dock's arguments for each way.
pub const RUN: &str = "--supervise";
pub const TASK: &str = "--early";
pub const AS_SHELL: &str = "--shell";
/// How long Explorer may take until its taskbar is there.
const EXPLORER_TIME: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    Not,
    Run,
    Task,
    Shell,
}

/// How it is now. Asks the Task Scheduler: needs COM.
pub fn how() -> How {
    how_of(
        shell().as_deref(),
        tasksched::look(NAME).is_some_and(|(on, _)| on),
        startup::user_run(NAME).is_some(),
    )
}

fn how_of(shell: Option<&str>, task: bool, run: bool) -> How {
    match (shell.is_some_and(is_ours), task, run) {
        (true, ..) => How::Shell,
        (_, true, _) => How::Task,
        (.., true) => How::Run,
        _ => How::Not,
    }
}

/// Whether a command runs the dock as the shell.
fn is_ours(command: &str) -> bool {
    let c = command.to_lowercase();
    c.contains(DOCK) && c.contains(AS_SHELL)
}

fn winlogon() -> Key {
    Key::new(Root::CurrentUser, WINLOGON)
}

/// What this user has in place of Explorer, if anything.
pub fn shell() -> Option<String> {
    let v = registry::value(&winlogon(), SHELL).ok()??;
    Some(v.text()).filter(|s| !s.trim().is_empty())
}

/// CrowShell is what Windows starts for this user.
pub fn is_shell() -> bool {
    shell().is_some_and(|s| is_ours(&s))
}

/// The command for one of the ways.
pub fn command(dock: &Path, args: &str) -> String {
    format!("\"{}\" {args}", dock.display())
}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell"))
}

/// Where the files are that bring Windows' desktop back without CrowShell.
pub fn rescue_folder() -> Option<PathBuf> {
    folder().map(|d| d.join("rescue"))
}

/// The shell this user had before, if it was not Explorer.
fn before_file() -> Option<PathBuf> {
    folder().map(|d| d.join("shell-before"))
}

const RESCUE_CMD: &str = "@echo off\r\n\
     rem Gives this user Windows' own desktop (Explorer) back, in place of CrowShell.\r\n\
     reg delete \"HKCU\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon\" /v Shell /f\r\n\
     start \"\" \"%SystemRoot%\\explorer.exe\"\r\n";

const RESCUE_REG: &str = "Windows Registry Editor Version 5.00\r\n\
     \r\n\
     ; Gives this user Windows' own desktop (Explorer) back, in place of CrowShell.\r\n\
     [HKEY_CURRENT_USER\\Software\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon]\r\n\
     \"Shell\"=-\r\n";

/// Writes the files that bring Windows' desktop back.
fn write_rescue() -> std::io::Result<()> {
    let dir = rescue_folder().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("Windows desktop back.cmd"), RESCUE_CMD)?;
    std::fs::write(dir.join("Windows desktop back.reg"), RESCUE_REG)
}

/// Makes CrowShell what Windows starts for this user. Only for a user who chose it, twice
/// asked.
pub fn take_over(dock: &Path) -> Result<(), String> {
    if !dock.is_file() {
        return Err("crowshell.exe is not next to Settings".into());
    }
    // Without a way back it is not done.
    write_rescue().map_err(|e| format!("the files to go back with can't be written: {e}"))?;
    if let (Some(old), Some(f)) = (shell().filter(|s| !is_ours(s)), before_file()) {
        std::fs::write(f, old).map_err(|e| format!("what was there can't be kept: {e}"))?;
    }
    set_shell(&command(dock, AS_SHELL)).map_err(|e| e.message().to_string())
}

fn set_shell(command: &str) -> crate::Result<()> {
    let v = Value::parse(SHELL, Kind::Text, command).map_err(|_| crate::Error::empty())?;
    registry::set(&winlogon(), &v)
}

/// Makes Explorer (or what was there before CrowShell) what Windows starts for this user.
/// Nothing happens where CrowShell isn't it. The next sign-in goes by it.
pub fn give_back() -> crate::Result<()> {
    if !is_shell() {
        return Ok(());
    }
    let file = before_file();
    let old = file
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .filter(|s| !s.trim().is_empty());
    match old {
        Some(s) => set_shell(s.trim())?,
        None => registry::delete_value(&winlogon(), SHELL)?,
    }
    if let Some(f) = file {
        let _ = std::fs::remove_file(f);
    }
    Ok(())
}

/// Does `start`, which starts Explorer: while this user's shell is another program, Explorer
/// takes itself for a window of files only, so for that moment it is not. Should that be cut
/// short, the next sign-in has Windows' desktop, not none.
pub(crate) fn with_explorer(start: impl FnOnce() -> crate::Result<()>) -> crate::Result<()> {
    let Some(ours) = shell().filter(|s| is_ours(s)) else {
        return start();
    };
    let _ = registry::delete_value(&winlogon(), SHELL);
    let started = start();
    let restore = move || {
        let since = std::time::Instant::now();
        while taskbar::primary().is_none() && since.elapsed() < EXPLORER_TIME {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let _ = set_shell(&ours);
    };
    if std::thread::Builder::new().spawn(restore).is_err() {
        eprintln!("CrowShell is not the shell any more");
    }
    started
}

/// The task: at this user's sign-in, at once, at ordinary priority (Windows' own default for
/// tasks is a low one, for the disk too), for as long as it likes. With the rights programs
/// have that the user starts: what the dock starts would get the dock's.
fn task_xml(dock: &Path, sid: &str) -> String {
    let x = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let dir = dock.parent().unwrap_or(Path::new(""));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Author>CrowShell</Author><Description>Starts CrowShell when you sign in (CrowShell Settings, Dock).</Description></RegistrationInfo>
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>false</AllowHardTerminate><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>
<Actions Context="Author"><Exec><Command>{}</Command><Arguments>{TASK}</Arguments><WorkingDirectory>{}</WorkingDirectory></Exec></Actions>
</Task>"#,
        x(&dock.to_string_lossy()),
        x(&dir.to_string_lossy()),
        sid = x(sid),
    )
}

/// Makes the task for the user with this `sid`. Windows lets administrators make one that
/// starts at sign-in.
pub fn make_task(dock: &Path, sid: &str) -> crate::Result<()> {
    tasksched::register_xml(NAME, &task_xml(dock, sid))
}

/// Takes the task away, if there is one.
pub fn remove_task() -> crate::Result<()> {
    match tasksched::look(NAME) {
        Some(_) => tasksched::delete(NAME),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_way_counts() {
        let ours = r#""C:\P\CrowShell\crowshell.exe" --shell"#;
        assert_eq!(how_of(None, false, false), How::Not);
        assert_eq!(how_of(None, false, true), How::Run);
        assert_eq!(how_of(None, true, true), How::Task);
        assert_eq!(how_of(Some(ours), true, true), How::Shell);
        assert_eq!(how_of(Some("explorer.exe"), false, true), How::Run);
        assert!(!is_ours(r#""C:\P\crowshell.exe" --supervise"#));
        let dock = Path::new(r"C:\Prög & co\crowshell.exe");
        assert!(is_ours(&command(dock, AS_SHELL)));
    }

    #[test]
    fn the_task_starts_at_once_and_stays() {
        let x = task_xml(Path::new(r"C:\A & B\crowshell.exe"), "S-1-5-21-1");
        assert!(x.contains("<LogonTrigger><Enabled>true</Enabled><UserId>S-1-5-21-1</UserId>"));
        assert!(x.contains(r"<Command>C:\A &amp; B\crowshell.exe</Command>"));
        assert!(x.contains(r"<WorkingDirectory>C:\A &amp; B</WorkingDirectory>"));
        assert!(x.contains("<Priority>4</Priority>") && x.contains(">PT0S<"));
        assert!(!x.contains("Delay"));
    }

    /// What Windows takes for a way back, as it says.
    #[test]
    fn the_way_back_names_the_right_value() {
        assert!(RESCUE_CMD.contains(&format!("HKCU\\{WINLOGON}\" /v {SHELL} /f")));
        assert!(RESCUE_REG.contains(&format!("[HKEY_CURRENT_USER\\{WINLOGON}]\r\n\"{SHELL}\"=-")));
    }
}
