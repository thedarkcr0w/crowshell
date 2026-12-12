//! CrowShell Terminal: PowerShell and Command Prompt in tabs and panes, in a native window
//! (Mica, dark mode, Direct2D). Each pane runs its shell in a pseudoconsole
//! (`crow_win32::pty`); the VT model in [`vt`] keeps the screen and scrollback, and the window
//! draws it.
//!
//! Profiles: PowerShell 7 (when installed), Windows PowerShell, Command Prompt, Git Bash
//! (when Git for Windows is installed), each WSL distribution, and the user's own; the "v"
//! menu lists them. What can be done and the keys for it are in [`cmds`]; Ctrl+Shift+P shows
//! them. How it looks and what it does is set in Settings (`crow_config::terminal`).
//!
//! The mouse: drag to select (Alt: a rectangle), double-click selects a word, a third click
//! the line, right-click copies the selection or pastes; Ctrl+click opens a link. A program
//! that takes the mouse gets it; Shift keeps it.
//!
//! - `crowshell-terminal [pwsh|powershell|cmd|<profile>] [--cwd DIR] [--run <command line>]`
//! - `--quake`: the window that slides down from the top of the screen (the dock starts it).
//! - `-Embedding`: Windows starts it so, to hand it a console program that another program
//!   started (`crow_win32::handoff`).
//! - `--snapshot out.png [command line]` renders the window offscreen after the command has
//!   run for a moment (`CROWSHELL_SNAPSHOT_MS`, default 2500; `CROWSHELL_SNAPSHOT_OVER` shows
//!   something: `palette`, `find:text`, `name`, `ask`, `split`, `tabs`, `mark`, `do:words`
//!   (the palette's command with these words)).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod app;
mod cmds;
mod draw;
mod find;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
#[cfg(test)]
mod harness;
mod keys;
mod mark;
mod model;
mod over;
mod panes;
mod profiles;
mod session;
mod vt;
mod widths;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use crow_config::terminal::{Handed, Terminal};
use crow_win32::handoff;
use crow_win32::msg::{self, *};
use crow_win32::{Hwnd, Window, WindowClass, WindowOptions, console, dpi};

use app::{App, Inbox};
use model::{Model, What};

const CLASS: &str = "CrowShell.Terminal";
/// The window that slides down from the top of the screen.
const QUAKE_CLASS: &str = "CrowShell.Terminal.Quake";
const MENU_CLASS: &str = "CrowShell.Terminal.Menu";
/// Posted to that window by the dock: come down, or go.
const TOGGLE_MESSAGE: &str = "CrowShell.Terminal.Toggle";
const MSG_PTY: u32 = WM_APP + 1;
/// A program was handed over.
const MSG_HANDED: u32 = WM_APP + 2;

const TAB_H: f32 = 46.0;
const PAD: f32 = 14.0;
const TAB_W: f32 = 210.0;
const TAB_MIN_W: f32 = 120.0;
const BTN: f32 = 32.0;
/// Caption buttons: width and height.
const CAP_W: f32 = 46.0;
const CAP_H: f32 = 36.0;
/// Free title bar left of the caption buttons, to drag the window by.
const DRAG_ROOM: f32 = 72.0;
const SNAPSHOT_SIZE: (f32, f32) = (1100.0, 680.0);

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// How Terminal was started.
#[derive(Default, PartialEq, Debug)]
struct Start {
    profile: Option<String>,
    cwd: Option<String>,
    /// A command line to run instead of a profile.
    run: Option<String>,
    quake: bool,
    /// By Windows, for a program that is to be handed over.
    embedding: bool,
    /// The file of a snapshot.
    snapshot: Option<String>,
    help: bool,
}

/// What follows `--run` in a command line, as it was written.
fn after_run(line: &str) -> Option<String> {
    let at = line.find(" --run ")?;
    let rest = line[at + " --run ".len()..].trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

fn parse(args: &[String]) -> Start {
    let mut s = Start::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cwd" | "-d" => s.cwd = it.next().cloned(),
            "--quake" => s.quake = true,
            "-Embedding" | "/Embedding" => s.embedding = true,
            "-h" | "--help" => s.help = true,
            "--snapshot" => {
                s.snapshot = it.next().cloned();
                let rest: Vec<String> = it.by_ref().cloned().collect();
                s.run = (!rest.is_empty()).then(|| rest.join(" "));
            }
            // All that follows, which is read as it was written.
            "--run" => break,
            other => s.profile = Some(other.to_string()),
        }
    }
    s
}

/// What runs a command line, and what to call it: scripts need a program that reads them.
fn runner(line: &str) -> (String, String) {
    let program = profiles::program_of(line).to_string();
    let file = program.rsplit(['\\', '/']).next().unwrap_or(&program);
    let (name, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    let command = match ext.to_ascii_lowercase().as_str() {
        "bat" | "cmd" => format!("cmd.exe /c \"{line}\""),
        "ps1" => {
            let rest = line.trim_start();
            let rest = rest
                .strip_prefix('"')
                .and_then(|r| r.split_once('"'))
                .map_or_else(
                    || rest.split_once(' ').map_or("", |r| r.1),
                    |r| r.1.trim_start(),
                );
            format!("powershell.exe -NoLogo -File \"{program}\" {rest}")
                .trim_end()
                .to_string()
        }
        _ => line.to_string(),
    };
    (command, name.to_string())
}

fn run(s: Start) -> crow_win32::Result<()> {
    let cfg = Terminal::load();
    let checking = std::env::var_os("CROWSHELL_TEST_MONITOR").is_some();
    let class_name = if s.quake { QUAKE_CLASS } else { CLASS };
    // There is one that slides down.
    if s.quake
        && let Some(h) = Hwnd::find_by_class(QUAKE_CLASS)
    {
        h.post(msg::register(TOGGLE_MESSAGE), 0, 0);
        return Ok(());
    }

    // Console programs that Windows hands over.
    let inbox = Inbox::default();
    let as_tabs = cfg.handed == Handed::Tab;
    let mut server = None;
    let (came, comes) = std::sync::mpsc::channel();
    let listens = s.embedding || (as_tabs && !checking && handoff::is_on());
    let window_of: Arc<std::sync::OnceLock<handoff::Teller>> = Arc::default();
    if listens && s.snapshot.is_none() && !s.quake {
        let (q, w) = (inbox.clone(), window_of.clone());
        let r = handoff::serve(!as_tabs, move |h| {
            if let Ok(mut q) = q.lock() {
                q.push_back(h);
            }
            let _ = came.send(());
            if let Some(tell) = w.get() {
                tell.post();
            }
        });
        match r {
            Ok(sv) => server = Some(sv),
            Err(e) if s.embedding => return Err(e),
            Err(_) => {}
        }
    }
    let mut maximize = false;
    if s.embedding {
        // Settings only asks whether it can be started.
        if comes.recv_timeout(Duration::from_secs(20)).is_err() {
            return Ok(());
        }
        let q = inbox.lock().ok();
        maximize = q.is_some_and(|q| q.front().is_some_and(|h| h.start.maximized));
    }

    let class = WindowClass::register_with(class_name, true)?;
    let opts = WindowOptions {
        title: "Terminal".into(),
        kind: Default::default(),
        width_dips: 1000.0,
        height_dips: 640.0,
        no_redirection_bitmap: false,
    };
    let reopen = cfg.restore
        && s.run.is_none()
        && s.profile.is_none()
        && s.cwd.is_none()
        && s.snapshot.is_none()
        && !s.embedding
        && !s.quake
        && Hwnd::find_by_class(CLASS).is_none();
    let mut model = Model::new(cfg, s.snapshot.clone(), s.cwd)?;
    model.quake = s.quake;
    let named = s.profile.as_deref();
    let profile = named.and_then(|p| profiles::named(&model.profiles, p));
    let mut app = App::new(model);
    // Not a window that is there for one program: it would take the others' place, and the
    // program would be run again the next time.
    app.keeps = s.snapshot.is_none() && !s.quake && !s.embedding && s.run.is_none();
    app.start = match (s.run, profile) {
        (Some(line), _) => {
            let (line, name) = runner(&line);
            vec![What::Line(line, name)]
        }
        (None, Some(p)) => vec![What::Profile(p)],
        (None, None) if s.embedding => {
            let mut q = inbox.lock().unwrap_or_else(|e| e.into_inner());
            q.pop_front().map(What::Handed).into_iter().collect()
        }
        (None, None) => Vec::new(),
    };
    (app.reopen, app.maximize) = (reopen, maximize);
    app.inbox = inbox;
    app.server = server;
    let snapshot = s.snapshot.is_some();
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing; without one, not at all.
    // Snapshots never show the window.
    let test_area = if snapshot {
        None
    } else {
        match crow_win32::monitor::test_area() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                return Ok(());
            }
        }
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    let _ = window_of.set(handoff::Teller::new(window.win(), MSG_HANDED));
    window.win().post(MSG_HANDED, 0, 0);
    if !snapshot {
        match test_area {
            Some(area) => window.show_inactive_in(area),
            None if s.quake => {
                window.win().post(msg::register(TOGGLE_MESSAGE), 0, 0);
            }
            None => {
                crow_ui::place::show(&window, class_name);
                if s.embedding {
                    window.win().hwnd().activate();
                }
            }
        }
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut s = parse(&args);
    if s.snapshot.is_none() {
        s.run = after_run(&console::command_line());
    }
    if s.help {
        eprintln!(
            "usage: crowshell-terminal [pwsh|powershell|cmd|PROFILE] [--cwd DIR] [--run COMMAND]\n       \
             crowshell-terminal --snapshot out.png [command line]"
        );
        return ExitCode::from(2);
    }
    match run(s) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(args: &[&str]) -> Start {
        parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn arguments() {
        let s = start(&["cmd", "--cwd", r"C:\a b"]);
        assert_eq!(s.profile.as_deref(), Some("cmd"));
        assert_eq!(s.cwd.as_deref(), Some(r"C:\a b"));
        assert!(start(&["--run", "x", "-h"]).run.is_none());
        let line = r#""C:\t.exe" --cwd x --run "C:\a b\x.bat" -q "two words""#;
        assert_eq!(
            after_run(line).as_deref(),
            Some(r#""C:\a b\x.bat" -q "two words""#)
        );
        assert_eq!(after_run(r"C:\t.exe --run "), None);
        let s = start(&["--snapshot", "o.png", "cmd", "/k", "dir"]);
        assert_eq!(s.run.as_deref(), Some("cmd /k dir"));
        assert!(start(&["-Embedding"]).embedding);
        assert_eq!(start(&[]), Start::default());
    }

    #[test]
    fn scripts_are_run_by_what_reads_them() {
        let (line, name) = runner(r#""C:\a b\x.bat" -q"#);
        assert_eq!(line, r#"cmd.exe /c ""C:\a b\x.bat" -q""#);
        assert_eq!(name, "x");
        let (line, _) = runner(r#""C:\a b\y.ps1" -q"#);
        assert_eq!(line, r#"powershell.exe -NoLogo -File "C:\a b\y.ps1" -q"#);
        assert_eq!(runner("ping x").0, "ping x");
    }
}
