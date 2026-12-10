//! Settings > Dock, "Start CrowShell when I sign in", and how (`crow_win32::signin`,
//! ADR-0006): after Windows' desktop as it always was, faster, or in its place. The last one
//! takes two clicks, and says how to get back.

use std::path::PathBuf;

use crow_win32::signin::{self, How};
use crow_win32::{Win, account, com, elevated, elevation, startup};

use crate::elevate;
use crate::page::{Armed, Note, Row, Tone, Worker, choice};

/// This takes the ids up to 9 of its page.
const SWITCH: usize = 1;
const USUAL: usize = 2;
const FASTER: usize = 3;
const INSTANTLY: usize = 4;
pub const LAST: usize = 9;

/// What [`elevate`] does for this.
pub const COMMAND: &str = "start-task";

pub struct SignIn {
    how: How,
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
        // For a look at the page.
        match std::env::var("CROWSHELL_SNAPSHOT_SIGN_IN").as_deref() {
            Ok("run") => self.how = How::Run,
            Ok("task") => self.how = How::Task,
            Ok("shell") => self.how = How::Shell,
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
        if self.how == How::Not {
            return rows;
        }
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
        rows
    }

    /// Something of [`SignIn::rows`] was clicked.
    pub fn click(&mut self, id: usize, win: Win) -> Note {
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
        (Ok(()), How::Not | How::Run | How::Shell, How::Task) => task(false),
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
