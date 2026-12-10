//! Settings > Dock, "Start CrowShell when I sign in", and how (`crow_win32::signin`,
//! ADR-0006): after Windows' desktop as it always was, faster, or in its place. The last one
//! takes two clicks, and says how to get back. Below it, what else keeps Windows' own shell
//! away: Task Manager's place (`crow_win32::taskmanager`), and all of it with one button.

use std::path::PathBuf;

use crow_win32::signin::{self, How};
use crow_win32::taskmanager::{self, Holder};
use crow_win32::{Win, account, com, elevated, elevation, folderverb, startup};

use crow_config::Settings;

use crate::elevate;
use crate::page::{Armed, Note, Row, Tone, Worker, choice};

/// This takes the ids up to 9 of its page.
const SWITCH: usize = 1;
const USUAL: usize = 2;
const FASTER: usize = 3;
const INSTANTLY: usize = 4;
const MANAGER: usize = 5;
const UPDATE: usize = 6;
const ALL: usize = 7;
pub const LAST: usize = 9;

/// What [`elevate`] does for this.
pub const COMMAND: &str = "start-task";
pub const TASK_MANAGER: &str = "task-manager";

pub struct SignIn {
    how: How,
    /// Who has Task Manager's place; whether that is an older Tasks.
    manager: Holder,
    older: bool,
    /// Folders open in Files.
    folders: bool,
    armed: Armed,
    worker: Worker<Note>,
}

/// The dock, next to this app.
fn dock() -> Option<PathBuf> {
    let here = std::env::current_exe().ok()?;
    Some(here.with_file_name("crowshell.exe")).filter(|p| p.is_file())
}

impl SignIn {
    pub fn new() -> Self {
        let mut s = Self {
            how: How::Not,
            manager: Holder::Windows,
            older: false,
            folders: false,
            armed: Armed::default(),
            worker: Worker::new(None),
        };
        s.refresh();
        s
    }

    pub fn refresh(&mut self) {
        // The window's thread has an apartment; a snapshot may have none.
        let _com = com::init_sta();
        self.how = signin::how();
        self.manager = taskmanager::holder();
        self.older =
            self.manager == Holder::Tasks && tasks().is_some_and(|t| taskmanager::outdated(&t));
        self.folders = folderverb::is_on();
        // For a look at the page.
        match std::env::var("CROWSHELL_SNAPSHOT_SIGN_IN").as_deref() {
            Ok("run") => self.how = How::Run,
            Ok("task") => self.how = How::Task,
            Ok("shell") => self.how = How::Shell,
            Ok("all") => {
                (self.how, self.manager) = (How::Shell, Holder::Tasks);
                self.folders = true;
            }
            _ => {}
        }
    }

    pub fn window(&mut self, win: Win) {
        self.worker.set_window(win);
    }

    pub fn busy(&self) -> bool {
        self.worker.busy()
    }

    pub fn woke(&mut self) -> Note {
        let note = self.worker.take().pop().flatten();
        if note.is_some() {
            self.refresh();
        }
        note
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![
            Row::new(
                '\u{E7B5}',
                "Start CrowShell when I sign in",
                "And again if it crashes. Only your account",
            )
            .switched(self.how != How::Not, SWITCH),
        ];
        if self.how != How::Not {
            self.how_rows(&mut rows);
        }
        rows
    }

    fn how_rows(&self, rows: &mut Vec<Row>) {
        let sub = match self.how {
            How::Task => "At once, beside Windows' desktop",
            How::Shell => "In place of Windows' desktop, which is never seen",
            _ => "When Windows' desktop is there and had its turn",
        };
        let mut instantly = match self.how {
            How::Shell => choice("Instantly", true, INSTANTLY),
            _ => self.armed.button("Instantly", INSTANTLY),
        };
        instantly.on = self.how == How::Shell;
        rows.push(Row::new('\u{E916}', "How it starts", sub).with(vec![
            choice("As always", self.how == How::Run, USUAL),
            choice("Faster", self.how == How::Task, FASTER),
            instantly,
        ]));
        if self.how == How::Shell || self.armed.is(INSTANTLY) {
            let folder = signin::rescue_folder().unwrap_or_default();
            rows.push(
                Row::new(
                    '\u{E7BA}',
                    "How to get Windows' desktop back",
                    "Hold Shift while you sign in. Or Ctrl+Alt+Del, Task Manager, Run new task: \
                     explorer",
                )
                .detail(format!(
                    "Or run Windows desktop back.cmd in {}",
                    folder.display()
                ))
                .tone(Tone::Warning),
            );
        }
    }

    /// What of Windows' own shell can still be seen, in words; nothing: all is away.
    fn left(&self, s: &Settings) -> Vec<&'static str> {
        let all = [
            (self.how == How::Shell, "Explorer at sign-in"),
            (s.without_explorer, "Explorer when it starts"),
            (s.replace_taskbar, "the taskbar"),
            (self.manager == Holder::Tasks, "Ctrl+Alt+Del's Task Manager"),
            (
                self.folders && s.folder_windows,
                "folders that programs open",
            ),
            (!s.windows_apps, "its apps in Start"),
            (s.win_key, "the Windows key"),
        ];
        all.iter().filter(|a| !a.0).map(|a| a.1).collect()
    }

    /// What keeps Windows' own shell away.
    pub fn shell_rows(&self, s: &Settings) -> Vec<Row> {
        let left = self.left(s);
        let mut all = match left.is_empty() {
            true => Row::new(
                '\u{E73E}',
                "Windows' own shell is away",
                "It doesn't start, and nothing opens it",
            ),
            false => {
                let sub = format!("Still Windows': {}", left.join(", "));
                Row::new('\u{E7BA}', "Replace all of Windows' shell", sub)
                    .with(vec![self.armed.button("Replace all of it", ALL)])
            }
        };
        if self.busy() {
            all.buttons.clear();
        }
        let ours = self.manager == Holder::Tasks;
        let sub = match &self.manager {
            Holder::Other(_) => "Another program has its place",
            Holder::Tasks if self.older => "Opens Tasks, but an older one",
            _ => "Opens Tasks. For everybody on this PC; Windows asks for an administrator",
        };
        let mut manager =
            Row::new('\u{E9F9}', "Ctrl+Alt+Del, Task Manager", sub).switched(ours, MANAGER);
        if ours && self.older {
            manager = manager.with(vec![crate::page::button("Update", UPDATE)]);
        }
        vec![all, manager]
    }

    /// Something of [`SignIn::rows`] was clicked.
    pub fn click(&mut self, id: usize, win: Win) -> Note {
        if id == ALL {
            return self.replace_all(win);
        }
        if id == MANAGER || id == UPDATE {
            if self.busy() {
                return None;
            }
            let on = id == UPDATE || self.manager != Holder::Tasks;
            self.worker.then(move |r| {
                r.send(Some(match give_manager(on) {
                    Ok(true) if on => ("Ctrl+Alt+Del's Task Manager is Tasks now.".into(), false),
                    Ok(true) => ("Task Manager is Windows' own again.".into(), false),
                    Ok(false) => ("Nothing was changed".into(), false),
                    Err(e) => (e, true),
                }));
            });
            return None;
        }
        let how = match id {
            SWITCH if self.how == How::Not => How::Run,
            SWITCH => How::Not,
            USUAL => How::Run,
            FASTER => How::Task,
            INSTANTLY => How::Shell,
            _ => return None,
        };
        if how == self.how || self.busy() {
            return None;
        }
        if how == How::Shell && !self.armed.click(id, win) {
            return Some((
                "CrowShell becomes your account's desktop, in place of Windows' (Explorer), the \
                 next time you sign in. Click again if you want that."
                    .into(),
                false,
            ));
        }
        let before = self.how;
        self.worker.then(move |r| r.send(Some(choose(how, before))));
        None
    }
}

impl SignIn {
    /// Everything that keeps Windows' own shell away, in one go.
    fn replace_all(&mut self, win: Win) -> Note {
        if self.busy() {
            return None;
        }
        if !self.armed.click(ALL, win) {
            return Some((
                "CrowShell becomes your desktop in place of Explorer from the next sign-in, and \
                 Tasks takes Task Manager's place. Click again if you want that. Shift held while \
                 signing in brings Windows' desktop back."
                    .into(),
                false,
            ));
        }
        let mut s = Settings::load();
        s.without_explorer = true;
        s.replace_taskbar = true;
        s.folder_windows = true;
        s.win_key = true;
        s.windows_apps = false;
        if let Some((wrong, true)) = crate::dock_page::save(&s) {
            return Some((wrong, true));
        }
        let before = self.how;
        self.worker.then(move |r| {
            let mut wrong = Vec::new();
            if !folderverb::is_on()
                && let Err(e) = folderverb::turn_on()
            {
                wrong.push(format!("Folders still open in Explorer: {}", e.message()));
            }
            if before != How::Shell {
                let (said, bad) = choose(How::Shell, before);
                if bad {
                    wrong.push(said);
                }
            }
            match give_manager(true) {
                Ok(true) => {}
                Ok(false) => wrong.push("Task Manager stays Windows' own".into()),
                Err(e) => wrong.push(e),
            }
            r.send(Some(match wrong.is_empty() {
                true => (
                    "Windows' own shell is gone from the next time you sign in.".into(),
                    false,
                ),
                false => (wrong.join(". "), true),
            }));
        });
        None
    }
}

/// The Tasks next to this app.
fn tasks() -> Option<PathBuf> {
    Some(dock()?.with_file_name("crowshell-tasks.exe")).filter(|p| p.is_file())
}

/// Gives Tasks Task Manager's place, or Windows; false: the user said no to Windows.
fn give_manager(on: bool) -> Result<bool, String> {
    let what = if on { "on" } else { "off" };
    match elevate::ask(&format!("{TASK_MANAGER} {what}"), |_| ()) {
        Ok(()) => Ok(true),
        Err(Some((text, true))) => Err(format!("Task Manager's place: {text}")),
        Err(_) => Ok(false),
    }
}

/// The same, in the elevated process.
pub fn task_manager(args: &[&str]) -> Result<(), String> {
    match args {
        ["on"] => taskmanager::take(&tasks().ok_or("crowshell-tasks.exe is not next to Settings")?),
        ["off"] => taskmanager::give_back(),
        _ => Err("Settings doesn't know how to do that".into()),
    }
}

/// Makes it start that way, and no other.
fn choose(how: How, before: How) -> (String, bool) {
    let Some(dock) = dock() else {
        return ("crowshell.exe is not next to Settings.".into(), true);
    };
    let run = |on: bool| {
        let command = signin::command(&dock, signin::RUN);
        startup::set_user_run(signin::NAME, on.then_some(command.as_str()))
            .map_err(|e| e.message().to_string())
    };
    let give_back = || signin::give_back().map_err(|e| e.message().to_string());
    // First the new way, then the old ones go: if something fails, one of them is left.
    let done = match how {
        How::Not => run(false).and_then(|()| give_back()),
        How::Run => run(true).and_then(|()| give_back()),
        How::Task => task(true)
            .and_then(|()| give_back())
            .and_then(|()| run(false)),
        How::Shell => signin::take_over(&dock).and_then(|()| run(false)),
    };
    let done = match (done, how, before) {
        // The rest is done by now, also where the user says no to this.
        (Ok(()), How::Not | How::Run | How::Shell, How::Task) => {
            task(false).map_err(|e| match e.is_empty() {
                true => "the task it started by until now is still there".into(),
                false => e,
            })
        }
        (r, ..) => r,
    };
    match done {
        Err(e) if e.is_empty() => ("Nothing was changed".into(), false),
        Err(e) => (format!("Couldn't change how CrowShell starts: {e}"), true),
        Ok(()) => {
            let said = match how {
                How::Not => "CrowShell will no longer start at sign-in.",
                How::Run => "CrowShell will start when you sign in.",
                How::Task => "CrowShell will start as soon as you sign in.",
                How::Shell => {
                    "CrowShell is your desktop from the next time you sign in. Hold Shift then \
                     to get Windows' back."
                }
            };
            (said.into(), false)
        }
    }
}

/// Makes the task that starts CrowShell, or removes it. Windows wants an administrator for
/// that: if this isn't one, it is asked for. `Err("")`: the user said no.
fn task(on: bool) -> Result<(), String> {
    let sid = account::user_sid().ok_or("Windows doesn't say who you are")?;
    let here = match (on, dock()) {
        (true, Some(d)) => signin::make_task(&d, &sid),
        (true, None) => return Err("crowshell.exe is not next to Settings".into()),
        (false, _) => signin::remove_task(),
    };
    let Err(e) = here else { return Ok(()) };
    if elevated::already() || !elevation::denied(&e) {
        return Err(e.message().to_string());
    }
    let what = if on { "on" } else { "off" };
    elevate::ask(&format!("{COMMAND} {what} {sid}"), |_| ()).map_err(|note| match note {
        Some((text, true)) => text,
        _ => String::new(),
    })
}

/// [`task`], in the elevated process: `on` or `off`, and who it is for.
pub fn command(args: &[&str]) -> Result<(), String> {
    let _com = com::init_mta();
    let r = match args {
        ["on", sid] if sid.starts_with("S-1-") => {
            let dock = dock().ok_or("crowshell.exe is not next to Settings")?;
            signin::make_task(&dock, sid)
        }
        ["off", ..] => signin::remove_task(),
        _ => return Err("Settings doesn't know how to do that".into()),
    };
    r.map_err(|e| e.message().to_string())
}
