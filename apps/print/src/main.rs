//! CrowShell Print: text files and pictures on paper. Notepad, Paint, Photos and Files start
//! it; the page itself is `crow_ui::print`.
//!
//! ```text
//! crowshell-print file.txt
//! crowshell-print picture.jpg [another.png ...]
//! crowshell-print --text <file> [--name <what it is called>] [--delete]
//! crowshell-print --snapshot out.png [--off] file ...
//! ```
//!
//! `--delete`: the file was only made to be printed. It goes once it is read, if it is in
//! the folder for temporary files.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod pictures;
mod text;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use crow_render::Renderer;
use crow_ui::print::{self, Document};
use crow_win32::{console, dpi};

struct Wanted {
    files: Vec<PathBuf>,
    text: bool,
    name: Option<String>,
    delete: bool,
    off: bool,
}

fn wanted(args: &[String]) -> Wanted {
    let mut w = Wanted {
        files: Vec::new(),
        text: false,
        name: None,
        delete: false,
        off: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--text" => w.text = true,
            "--name" => w.name = it.next().cloned(),
            "--delete" => w.delete = true,
            "--off" => w.off = true,
            f => w.files.push(PathBuf::from(f)),
        }
    }
    w
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Only what was made for us goes away.
fn may_go(p: &Path) -> bool {
    p.parent() == Some(&*std::env::temp_dir())
        && p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("crowshell-print-"))
}

fn document(r: &Renderer, w: &Wanted) -> crow_win32::Result<Arc<dyn Document>> {
    let Some(first) = w.files.first() else {
        eprintln!("crowshell-print file ...");
        return Err(crow_win32::Error::empty());
    };
    let name = w.name.clone().unwrap_or_else(|| name_of(first));
    if !w.text && r.file_image_size(&first.to_string_lossy()).is_ok() {
        return Ok(Arc::new(pictures::Pictures::new(
            r,
            w.files.clone(),
            w.delete.then(|| name.clone()),
        )));
    }
    let bytes = std::fs::read(first)?;
    if w.delete && may_go(first) {
        let _ = std::fs::remove_file(first);
    }
    Ok(Arc::new(text::Text::new(name, &bytes)))
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let _ = crow_ui::glass::load();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = crow_ui::app::snapshot_arg(&mut args);
    let w = wanted(&args);
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        let doc = document(&r, &w)?;
        match shot {
            Some(out) => print::snapshot(doc, &r, &out, w.off),
            None => {
                print::run(doc, r)?;
                // A picture that was only made for this, once it is printed.
                for f in w.files.iter().filter(|f| w.delete && may_go(f)) {
                    let _ = std::fs::remove_file(f);
                }
                Ok(())
            }
        }
    };
    match go() {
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

    #[test]
    fn arguments() {
        let a: Vec<String> = ["--text", "a b.txt", "--name", "Notes", "--delete"]
            .map(String::from)
            .to_vec();
        let w = wanted(&a);
        assert_eq!(w.files, [PathBuf::from("a b.txt")]);
        assert!(w.text && w.delete && !w.off);
        assert_eq!(w.name.as_deref(), Some("Notes"));
        assert!(may_go(&std::env::temp_dir().join("crowshell-print-1.txt")));
        assert!(!may_go(&std::env::temp_dir().join("mine.txt")));
        assert!(!may_go(Path::new("C:\\crowshell-print-1.txt")));
    }
}
