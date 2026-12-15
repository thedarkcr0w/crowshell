//! Settings > USB screens > Show before signing in: a task of Windows' Task Scheduler that runs
//! as the system when the PC starts (`\CrowShell USB screens`, a boot trigger) a copy of the
//! program that draws (`%ProgramFiles%\CrowShell\crowshell-gadgets.exe --usb-screen --boot`),
//! which draws from a copy of the screens' settings in `%ProgramData%\CrowShell`, until the
//! user's own program asks for the screens at sign-in (`crow_win32` names the event it raises).
//!
//! Made and taken away by this program run as an administrator for that one thing
//! ([`COMMAND`], `crate::elevate`). The copies are where only administrators can write: the
//! program folder as Program Files is, the settings folder given rules of its own
//! ([`crow_win32::security::admins_only`]): what the system runs and reads is never what a
//! user could change. That is also why the copy of the settings is not written by the user's
//! Settings each time they change (a folder the user may write, read by the system, would let
//! them hand the system any file to decode): it is made again through the administrator's step
//! ("Update the copy" on the page, when they differ). The background picture or film is copied
//! along, so that the system reads nothing in the user's folders.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/taskschd/boottrigger>
//! - <https://learn.microsoft.com/en-us/windows/win32/taskschd/task-scheduler-schema>

use std::path::{Path, PathBuf};

use crow_config::usbscreen::UsbScreens;

/// What `--elevated` is told.
pub const COMMAND: &str = "usbscreen-boot";
/// The task, in the scheduler's root folder.
const TASK: &str = "CrowShell USB screens";
const PROGRAM: &str = "crowshell-gadgets.exe";

/// Where the copy of the program is (beside Tasks' copy for Task Manager's place).
fn program_copy() -> Option<PathBuf> {
    let dir = crow_win32::files::known_folder(crow_win32::files::Known::ProgramFiles)?;
    Some(PathBuf::from(dir).join("CrowShell").join(PROGRAM))
}

/// Where the copy of the settings and the backgrounds are.
fn data() -> Option<PathBuf> {
    UsbScreens::machine_path().and_then(|p| p.parent().map(Path::to_path_buf))
}

/// What the page asks the elevated step to do.
pub fn arguments(on: bool) -> String {
    match (on, UsbScreens::path()) {
        (true, Some(user)) => format!("{COMMAND} on \"{}\"", user.display()),
        _ => format!("{COMMAND} off"),
    }
}

/// Whether the copy that draws before signing in is there.
pub fn installed() -> bool {
    program_copy().is_some_and(|p| p.is_file())
        && UsbScreens::machine_path().is_some_and(|p| p.is_file())
}

/// Whether the user's settings are other than the copy's (it should be made again).
pub fn copy_is_older(all: &UsbScreens) -> bool {
    let (Some(data), Some(path)) = (data(), UsbScreens::machine_path()) else {
        return false;
    };
    let (want, _) = plan(all, &data);
    UsbScreens::load_from(&path) != want
}

/// What the copy is (pure): the user's settings with each background as its copy in `data`,
/// and what is copied there. Only screens that are on are kept.
pub fn plan(all: &UsbScreens, data: &Path) -> (UsbScreens, Vec<(PathBuf, PathBuf)>) {
    let mut copy = UsbScreens {
        screens: all.screens.iter().filter(|s| s.on).cloned().collect(),
        before_sign_in: true,
    };
    let mut files = Vec::new();
    for s in &mut copy.screens {
        let from = PathBuf::from(&s.backdrop.file);
        if s.backdrop.file.is_empty() {
            continue;
        }
        let ext = from
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let to = data.join(format!("background-{}.{ext}", s.serial));
        s.backdrop.file = to.to_string_lossy().into_owned();
        files.push((from, to));
    }
    (copy, files)
}

/// The task as Windows describes it (pure): at the PC's start, as the system, for as long as
/// it runs, at a low priority, one at a time.
pub fn task_xml(program: &str) -> String {
    let x = |t: &str| {
        t.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Author>CrowShell</Author><Description>Gadgets on the USB screens before anyone signs in (Settings, USB screens)</Description></RegistrationInfo>
<Triggers><BootTrigger><Enabled>true</Enabled></BootTrigger></Triggers>
<Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>7</Priority><AllowHardTerminate>true</AllowHardTerminate></Settings>
<Actions Context="Author"><Exec><Command>{}</Command><Arguments>--usb-screen --boot</Arguments></Exec></Actions>
</Task>"#,
        x(program)
    )
}

/// Done as an administrator: `on <the user's usbscreen.ini>` or `off`.
pub fn command(args: &[&str]) -> Result<(), String> {
    match args {
        ["on", user] => switch_on(Path::new(user)),
        ["off"] => switch_off(),
        _ => Err("Settings doesn't know how to do that".into()),
    }
}

fn switch_on(user: &Path) -> Result<(), String> {
    let io = |what: &'static str| move |e: std::io::Error| format!("{what}: {e}");
    let from = std::env::current_exe()
        .ok()
        .and_then(|me| Some(me.parent()?.join(PROGRAM)))
        .filter(|p| p.is_file())
        .ok_or("crowshell-gadgets.exe is not next to Settings")?;
    let program = program_copy().ok_or("Windows doesn't say where programs are kept")?;
    let data = data().ok_or("Windows doesn't say where programs keep their data")?;
    let all = UsbScreens::load_from(user);
    let (copy, files) = plan(&all, &data);
    std::fs::create_dir_all(&data).map_err(io("The folder can't be made"))?;
    crow_win32::security::admins_only(&data)
        .map_err(|e| format!("The folder can't be kept from users: {}", e.message()))?;
    for (from, to) in &files {
        // A background that is not there is the color: nothing to copy.
        if from.is_file() {
            std::fs::copy(from, to).map_err(io("The background can't be copied"))?;
        }
    }
    let path = UsbScreens::machine_path().ok_or("Windows doesn't say where data is kept")?;
    std::fs::write(&path, copy.to_text()).map_err(io("The settings can't be copied"))?;
    // The program, as Tasks' copy is: it may run just now (a program that runs can get
    // another name, but not go).
    let dir = program.parent().ok_or("No folder for the program")?;
    std::fs::create_dir_all(dir).map_err(io("The program's folder can't be made"))?;
    let new = program.with_extension("new");
    std::fs::copy(&from, &new).map_err(io("The program can't be copied"))?;
    let old = program.with_extension(format!("old-{}", std::process::id()));
    if program.exists() {
        std::fs::rename(&program, &old).map_err(io("The program can't be copied"))?;
    }
    std::fs::rename(&new, &program).map_err(io("The program can't be copied"))?;
    let _ = std::fs::remove_file(&old);
    let xml = task_xml(&program.to_string_lossy());
    crow_win32::tasksched::register_as_system(TASK, &xml)
        .map_err(|e| format!("Windows didn't make the task: {}", e.message()))
}

fn switch_off() -> Result<(), String> {
    // There may be none.
    let _ = crow_win32::tasksched::delete(TASK);
    if let Some(p) = program_copy() {
        let _ = std::fs::remove_file(&p);
        if let Some(dir) = p.parent() {
            let _ = std::fs::remove_dir(dir); // only when nothing is in it (Tasks' copy)
        }
    }
    if let Some(data) = data()
        && let Ok(list) = std::fs::read_dir(&data)
    {
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "usbscreen.ini" || name.starts_with("background-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let _ = std::fs::remove_dir(&data);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_has_its_own_backgrounds_and_only_screens_that_are_on() {
        let mut all = UsbScreens::default();
        let a = all.get_mut("A1");
        a.on = true;
        a.backdrop.file = r"C:\Users\me\Videos\Rain.MP4".into();
        all.get_mut("B2").backdrop.file = r"C:\x.png".into();
        let c = all.get_mut("C3");
        c.on = true;
        let data = Path::new(r"C:\ProgramData\CrowShell");
        let (copy, files) = plan(&all, data);
        assert!(copy.before_sign_in);
        assert_eq!(copy.screens.len(), 2);
        assert_eq!(
            copy.get("A1").backdrop.file,
            r"C:\ProgramData\CrowShell\background-A1.mp4"
        );
        assert!(copy.get("C3").backdrop.file.is_empty());
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, Path::new(r"C:\Users\me\Videos\Rain.MP4"));
        // What is written goes round as it is.
        assert_eq!(UsbScreens::parse(&copy.to_text()), copy);
    }

    #[test]
    fn the_task_runs_as_the_system_at_the_start() {
        let x = task_xml(r"C:\Program Files\CrowShell & Co\crowshell-gadgets.exe");
        assert!(x.contains("<BootTrigger><Enabled>true</Enabled></BootTrigger>"));
        assert!(x.contains("<UserId>S-1-5-18</UserId>"));
        assert!(x.contains(
            r"<Command>C:\Program Files\CrowShell &amp; Co\crowshell-gadgets.exe</Command>"
        ));
        assert!(x.contains("<Arguments>--usb-screen --boot</Arguments>"));
        assert!(x.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(arguments(false).ends_with("off"));
        assert!(command(&["sideways"]).is_err());
    }
}
