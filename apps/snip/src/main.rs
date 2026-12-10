//! CrowShell Snip: what comes after a screenshot of the dock's (Win+Shift+S), and films of
//! the screen. Each is a process of its own that ends when it is closed; the dock stays small.
//!
//! ```text
//! crowshell-snip picture.png                     the editor
//! crowshell-snip --shot picture.png [l t r b]    the card in the corner of that area
//! crowshell-snip --text picture.png [l t r b]    copies the words in it, and shows the card
//! crowshell-snip --film display|part l t r b     records a display, or a part of one
//! crowshell-snip --film window <handle>          records a window
//!     [--sound] [--microphone] [--now] [--rate 60]
//! crowshell-snip --stop                          ends the recording
//! crowshell-snip --snapshot out.png [editor|card|text|film|soon|saved|failed] [picture.png]
//! ```

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod cards;
mod editor;
mod film;
mod floating;
mod marks;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use crow_render::{Backend, Pixels, Renderer};
use crow_ui::app;
use crow_win32::filming::{self, What};
use crow_win32::shell::Bgra;
use crow_win32::{Hwnd, PxRect, console, dpi, monitor};

use cards::Card;
use floating::Place;

/// A CrowShell app beside this one.
pub fn sibling(exe: &str) -> String {
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(exe)
        .to_string_lossy()
        .into_owned()
}

pub fn show_in_files(file: &Path) {
    let arg = format!("--select \"{}\"", file.display());
    if let Err(e) = crow_win32::shell::run(&sibling("crowshell-files.exe"), &arg) {
        eprintln!("Files: {e}");
    }
}

/// The lines of text in a picture. Waits: not on a window's thread.
pub fn text_in(p: &Bgra) -> Result<Vec<String>, String> {
    match crow_win32::ocr::read(p) {
        Ok(lines) => Ok(lines.into_iter().map(|l| l.text).collect()),
        Err(e) => Err(format!(
            "Windows can't read text: {}. A language pack may be missing (Settings, Language).",
            e.message().trim().trim_end_matches('.')
        )),
    }
}

fn picture(r: &Renderer, path: &Path) -> crow_win32::Result<Pixels> {
    r.decode_bytes(&std::fs::read(path)?, u32::MAX)
}

fn edit(r: &Renderer, path: &Path) -> crow_win32::Result<()> {
    let pixels = picture(r, path)?;
    // As large as it needs to be to show it all.
    let k = dpi::system_dpi() as f32 / 96.0;
    let (w, h) = (pixels.width as f32 / k, pixels.height as f32 / k);
    let most = monitor::primary().map_or(editor::SIZE, |m| {
        let w = m.work;
        (w.width() as f32 / k * 0.86, w.height() as f32 / k * 0.86)
    });
    let size = (
        (w + 44.0).clamp(editor::MIN.0, most.0.max(editor::MIN.0)),
        (h + 120.0).clamp(editor::MIN.1, most.1.max(editor::MIN.1)),
    );
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let o = app::Options {
        class: editor::CLASS,
        title: format!("{name} - Screenshot"),
        size,
        min: editor::MIN,
        caption: editor::TITLE_H,
        backend: Backend::Software,
    };
    let e = editor::Editor::new(r, path, pixels)?;
    app::run(o, r.clone(), e)
}

fn rect(args: &[String]) -> Option<PxRect> {
    let v: Vec<i32> = args.iter().map_while(|a| a.parse().ok()).collect();
    match v[..] {
        [left, top, right, bottom, ..] if right > left && bottom > top => Some(PxRect {
            left,
            top,
            right,
            bottom,
        }),
        _ => None,
    }
}

/// Where a card goes: the free part of the display given, or of the main one.
fn area(args: &[String]) -> PxRect {
    rect(args)
        .and_then(|r| monitor::containing((r.left + r.right) / 2, (r.top + r.bottom) / 2))
        .or_else(monitor::primary)
        .map(|m| m.work)
        .unwrap_or_default()
}

const CARD_CLASS: &str = "CrowShell.Snip.Card";

fn shot_card(r: &Renderer, path: &Path) -> crow_win32::Result<Card> {
    let thumb = r.decode_bytes(&std::fs::read(path)?, 640)?;
    Ok(Card {
        title: "Screenshot taken".into(),
        lines: vec!["Copied and saved. Click to draw on it.".into()],
        picture: Some(r.image_from_pixels(&thumb, 96.0)?),
        file: Some(path.to_path_buf()),
        copy: None,
        clicked: Rc::new(Cell::new(false)),
    })
}

fn text_card(found: Result<Vec<String>, String>) -> Card {
    let (title, lines, copy) = match found {
        Ok(l) if l.is_empty() => (
            "No words found".to_string(),
            vec!["Nothing was copied.".into()],
            None,
        ),
        Ok(l) => {
            let text = l.join("\r\n");
            ("Text copied".into(), l, Some(text))
        }
        Err(e) => ("Text not read".into(), vec![e], None),
    };
    Card {
        title,
        lines,
        picture: None,
        file: None,
        copy,
        clicked: Rc::new(Cell::new(false)),
    }
}

/// A picture the dock made only to be read: it goes away again.
fn is_ours(path: &Path) -> bool {
    path.parent() == Some(&*std::env::temp_dir())
        && path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("crowshell-text-"))
}

fn run_film(r: Renderer, mut args: Vec<String>) -> crow_win32::Result<()> {
    if let Some(h) = Hwnd::find_by_class(film::CLASS) {
        h.post(film::STOP, 0, 0);
        return Ok(());
    }
    let mut flag = |name: &str| {
        let n = args.len();
        args.retain(|a| a != name);
        args.len() < n
    };
    let (sound, microphone, now) = (flag("--sound"), flag("--microphone"), flag("--now"));
    let mut rate = 60;
    if let Some(i) = args.iter().position(|a| a == "--rate")
        && let Some(n) = args.get(i + 1).and_then(|n| n.parse().ok())
    {
        rate = n;
    }
    let at = rect(args.get(1..).unwrap_or_default());
    let what = match (args.first().map(String::as_str), at) {
        (Some("display"), Some(r)) => What::Display(r),
        (Some("part"), Some(r)) => What::Part(r),
        (Some("window"), _) => {
            let h = args.get(1).and_then(|a| a.parse().ok());
            match h.map(Hwnd::from_isize).filter(|h| h.is_window()) {
                Some(h) => What::Window(h),
                None => {
                    eprintln!("there is no such window");
                    return Ok(());
                }
            }
        }
        _ => {
            eprintln!("--film display|part l t r b, or window <handle>");
            return Ok(());
        }
    };
    let place = match what {
        What::Display(r) | What::Part(r) => Some(r),
        What::Window(h) => h.rect(),
    };
    let area = place
        .and_then(|r| monitor::containing((r.left + r.right) / 2, (r.top + r.bottom) / 2))
        .or_else(monitor::primary)
        .map(|m| m.work)
        .unwrap_or_default();
    let options = filming::Options {
        rate,
        sound,
        microphone,
        pointer: true,
    };
    let mut face = if filming::possible() {
        match film::new_path() {
            Ok(p) => film::Film::new(what, options, p, if now { 0 } else { 3 }),
            Err(e) => film::Film::failed(format!("Videos: {e}")),
        }
    } else {
        film::Film::failed("This Windows can't record the screen.".into())
    };
    let frame = match what {
        What::Part(p) if monitor::test_area() == Ok(None) => film::frame(&r, p)
            .inspect_err(|e| eprintln!("frame: {e}"))
            .ok(),
        _ => None,
    };
    face.frame = frame.as_ref().map(film::Frame::win);
    floating::run(film::CLASS, "Recording", Place::Top, area, true, r, face)
}

fn snapshot(r: &Renderer, out: &str, args: &[String]) -> crow_win32::Result<()> {
    let display = What::Display(PxRect::default());
    let options = filming::Options {
        rate: 60,
        sound: true,
        microphone: false,
        pointer: true,
    };
    let made_up = || {
        r.pixels(900, 520, 96, |c| {
            c.clear(crow_render::Color::rgba(240, 242, 246, 1.0));
            let words = r.text_style(
                "Segoe UI",
                26.0,
                crow_render::WEIGHT_NORMAL,
                crow_render::Align::Leading,
            );
            if let Ok(style) = words {
                for i in 0..8 {
                    let line: Vec<u16> = format!("Line {i} of the picture, with words to be read")
                        .encode_utf16()
                        .collect();
                    let at = crow_render::Rect::new(60.0, 40.0 + i as f32 * 54.0, 780.0, 40.0);
                    c.text(&line, &style, at, crow_render::Color::rgba(30, 34, 44, 1.0));
                }
            }
        })
    };
    let given = args.get(1).map(PathBuf::from);
    let pixels = match &given {
        Some(p) => picture(r, p)?,
        None => made_up()?,
    };
    match args.first().map(String::as_str) {
        Some("card") => {
            let mut c = text_card(Ok(Vec::new()));
            c.title = "Screenshot taken".into();
            c.lines = vec!["Copied and saved. Click to draw on it.".into()];
            c.picture = Some(r.image_from_pixels(&pixels, 96.0)?);
            c.file = Some(PathBuf::from("a.png"));
            floating::snapshot(out, r, &mut c)
        }
        Some("text") => floating::snapshot(out, r, &mut text_card(text_in(&editor::bgra(pixels)))),
        Some("failed") => {
            let mut f = film::Film::failed("This Windows can't record the screen.".into());
            floating::snapshot(out, r, &mut f)
        }
        Some("film" | "soon") => {
            let mut f = film::Film::new(display, options, PathBuf::new(), 3);
            floating::snapshot(out, r, &mut f)
        }
        Some("saved") => {
            let mut f = film::Film::saved();
            floating::snapshot(out, r, &mut f)
        }
        _ => {
            let mut e = editor::Editor::new(r, Path::new("Screenshot.png"), pixels)?;
            e.demo(r);
            app::snapshot(out, editor::SIZE, r, &mut e, |_| ())
        }
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let _ = crow_ui::glass::load();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        let r = Renderer::new()?;
        if let Some(out) = shot {
            return snapshot(&r, &out, &args);
        }
        match args.first().map(String::as_str) {
            Some("--stop") => {
                if let Some(h) = Hwnd::find_by_class(film::CLASS) {
                    h.post(film::STOP, 0, 0);
                }
                Ok(())
            }
            Some("--film") => run_film(r, args.split_off(1)),
            Some("--text") if args.len() > 1 => {
                let path = PathBuf::from(&args[1]);
                let p = picture(&r, &path);
                if is_ours(&path) {
                    let _ = std::fs::remove_file(&path);
                }
                // The words are read on a thread without windows, as Windows asks.
                let p = editor::bgra(p?);
                let read = std::thread::spawn(move || {
                    let _com = crow_win32::com::init_mta();
                    text_in(&p)
                });
                let found = read.join().unwrap_or_else(|_| Err("It went wrong.".into()));
                let area = area(&args[2..]);
                let card = text_card(found);
                floating::run(CARD_CLASS, "Text", Place::Corner, area, true, r, card)
            }
            Some("--shot") if args.len() > 1 => {
                let path = PathBuf::from(&args[1]);
                // Only the newest shows.
                if let Some(h) = Hwnd::find_by_class(CARD_CLASS) {
                    h.request_close();
                }
                let card = shot_card(&r, &path)?;
                let clicked = card.clicked.clone();
                let area = area(&args[2..]);
                let title = "Screenshot";
                floating::run(
                    CARD_CLASS,
                    title,
                    Place::Corner,
                    area,
                    true,
                    r.clone(),
                    card,
                )?;
                match clicked.get() {
                    true => edit(&r, &path),
                    false => Ok(()),
                }
            }
            Some(p) if !p.starts_with("--") => edit(&r, Path::new(p)),
            _ => {
                eprintln!("crowshell-snip picture.png");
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
        let a = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let r = rect(&a("-10 0 100 50")).unwrap();
        assert_eq!((r.left, r.width(), r.height()), (-10, 110, 50));
        assert_eq!(rect(&a("1 2 3")), None);
        assert_eq!(rect(&a("5 5 5 9")), None);
        assert!(is_ours(&std::env::temp_dir().join("crowshell-text-1.png")));
        assert!(!is_ours(Path::new("C:\\crowshell-text-1.png")));
        assert_eq!(film::minutes(3661.0), "1:01:01");
    }
}
