//! CrowShell Sticky Notes: Windows 7's, done again. Colored paper on the screen to write on,
//! saved as it is written.
//!
//! - `crowshell-notes.exe`: all notes, in front; a first one if there are none.
//! - `--start`: the notes that were on the screen when the user signed out (at sign-in).
//! - `--new [x y]`: a new note, and where its middle goes.
//! - `--list`: all notes in a list, with a search and the deleted ones.
//! - `--show <id>`, `--restore <id>`: a note; a deleted one, back (the list's).
//! - `--arrived`: the gadgets handed over the notes they had.
//! - `--quit`: ends it until the next start.
//! - `--snapshot out.png [list|menu|preview]`: draws made-up notes to a file, without a display.
//!
//! Writing: Ctrl+B, I, U, T (struck through), Ctrl+Shift+A (capitals), Ctrl+Shift+> and <
//! (size), Ctrl+L, E, R (left, centered, right), Ctrl+1, 2, 5 (spacing), Ctrl+Shift+L
//! (lists), Ctrl+Shift+C or "[ ] " (boxes to tick), Ctrl+N (new note), Ctrl+D (delete).

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod edit;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
mod host;
mod list;
mod paper;
// The gadgets' way of keeping a place on the screens, of which the notes need a part.
#[allow(dead_code)]
#[path = "../../gadgets/src/place.rs"]
mod place;
mod sheet;
mod snapshot;
mod store;
mod text;
mod when;
mod window;

use std::process::ExitCode;

use crow_win32::{console, dpi};

use crate::host::Wish;

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let number = |i| arg(i).and_then(|s| s.parse::<i32>().ok());
    let id = arg(1).and_then(|s| s.parse::<u32>().ok());
    let result = match (arg(0), id) {
        (None, _) => host::run(Wish::Open),
        (Some("--start"), _) => host::run(Wish::SignIn),
        (Some("--new"), _) => host::run(Wish::New(number(1).zip(number(2)))),
        (Some("--show"), Some(id)) => host::run(Wish::Show(id)),
        (Some("--restore"), Some(id)) => host::run(Wish::Restore(id)),
        (Some("--arrived"), _) => host::run(Wish::Arrived),
        (Some("--quit"), _) => host::run(Wish::Quit),
        (Some("--list"), _) => list::run(),
        (Some("--snapshot"), _) if arg(1).is_some() => {
            snapshot::run(arg(1).unwrap_or_default(), arg(2))
        }
        _ => {
            eprintln!(
                "usage: crowshell-notes [--new [x y] | --list | --start | --quit | \
                 --snapshot out.png [list|menu|preview]]"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}
