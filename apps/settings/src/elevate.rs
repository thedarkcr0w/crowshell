//! What pages do as an administrator: this program runs itself elevated for one thing
//! (`--elevated WHAT ...`) and tells the page how far it is, line by line.

use crow_win32::elevated::{self, Teller};

use crate::page::Note;

pub const FLAG: &str = "--elevated";
/// Before a line that says why it didn't work.
const WRONG: char = '!';

/// Does it: `args` is what came after [`FLAG`], the pipe's name last. The exit code.
pub fn command(args: &[String]) -> u32 {
    let Some((pipe, args)) = args.split_last() else {
        return 87; // ERROR_INVALID_PARAMETER
    };
    let mut t = Teller::open(pipe);
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some((what, args)) = words.split_first() else {
        return 87;
    };
    let r = match *what {
        "features" | "feature" | "capability" => crate::features_page::command(what, args, &mut t),
        "developer" => crate::developer_page::command(args),
        "scheduling" => crate::gaming_page::command(args),
        "leftovers" | "clean" | "label" | "optimize" | "compact" => {
            crate::storage_more::command(what, args, &mut t)
        }
        crate::sign_in::COMMAND => crate::sign_in::command(args),
        crate::sign_in::TASK_MANAGER => crate::sign_in::task_manager(args),
        crate::usbscreen_boot::COMMAND => crate::usbscreen_boot::command(args),
        "other-products" => crate::update_page::other_products(args),
        _ => Err("Settings doesn't know how to do that".into()),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            t.say(&format!("{WRONG}{e}"));
            1
        }
    }
}

/// Asks for it, from a worker, and hands on each line it tells; `Err` is the note to show.
pub fn ask(args: &str, mut line: impl FnMut(&str)) -> Result<(), Note> {
    let mut wrong = None;
    let end = elevated::told(&format!("{FLAG} {args}"), |l| match l.strip_prefix(WRONG) {
        Some(w) => wrong = Some(w.to_string()),
        None => line(l),
    });
    match end {
        Ok(0) => Ok(()),
        Err(e) if elevated::cancelled(&e) => Err(Some(("Nothing was changed".into(), false))),
        Err(e) => Err(Some((format!("It didn't work: {}", e.message()), true))),
        Ok(n) => {
            let why = wrong.unwrap_or_else(|| format!("error {n}"));
            Err(Some((format!("It didn't work: {why}"), true)))
        }
    }
}
