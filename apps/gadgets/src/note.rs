//! The sticky note, as the gallery shows it. Notes are a program of their own (Sticky Notes,
//! `crowshell-notes.exe`); adding one here makes one there, and the notes there were among
//! the gadgets go there.

use std::path::{Path, PathBuf};

use crow_render::{Canvas, Color, Rect};

use crate::gadget::{Gadget, Kind, Kit, Look, Type, black};
use crate::store::Store;

const SIZE: (f32, f32) = (220.0, 200.0);
const STRIP: f32 = 26.0;

pub struct Note;

impl Gadget for Note {
    fn size(&self) -> (f32, f32) {
        SIZE
    }

    fn has_settings(&self) -> bool {
        false
    }

    fn own_buttons(&self) -> bool {
        true
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, _look: Look) {
        let rgb = |r, g, b| Color::rgba(r, g, b, 1.0);
        let (w, h) = SIZE;
        let sheet = Rect::new(0.0, 0.0, w, h);
        c.shadow(sheet, 1.0, 1.0, 4.0, black(0.22));
        c.shadow(sheet, 2.0, 4.0, 18.0, black(0.26));
        c.fill_round_rect_vgradient(sheet, 0.0, rgb(254, 254, 206), rgb(252, 247, 154));
        c.fill_rect(Rect::new(0.0, 0.0, w, STRIP), rgb(247, 243, 156));
        kit.text(
            c,
            "Milk, bread, eggs\nCall Grandma\nWater the plants",
            Type::of("Segoe Print", 14.0).wrapped(),
            Rect::new(11.0, STRIP + 6.0, w - 22.0, h - STRIP - 16.0),
            rgb(0, 0, 0),
        );
    }
}

fn program() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join("crowshell-notes.exe");
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

fn run(args: &str) {
    let Some(p) = program() else {
        return eprintln!("crowshell-notes.exe is missing");
    };
    if let Err(e) = crow_win32::shell::run(&p, args) {
        eprintln!("notes not opened: {e}");
    }
}

/// Opens the notes, in front.
pub fn open() {
    run("");
}

/// A new note, with its middle at a place.
pub fn add(at: Option<(i32, i32)>) {
    match at {
        Some((x, y)) => run(&format!("--new {x} {y}")),
        None => run("--new"),
    }
}

/// Gives the notes among the gadgets to Sticky Notes. Where that is not installed they wait.
pub fn hand_over(store: &mut Store) {
    if program().is_none() {
        return;
    }
    let Some(file) = Store::path() else { return };
    match leave(store, &file) {
        Ok(true) => {
            store.save();
            run("--arrived");
        }
        Ok(false) => {}
        Err(e) => eprintln!("notes not handed over: {e}"),
    }
}

/// Takes the notes out of the store, once they are in a file for Sticky Notes beside the
/// gadgets' `file`. Whether there were any.
fn leave(store: &mut Store, file: &Path) -> std::io::Result<bool> {
    let (notes, others) = store
        .items
        .iter()
        .cloned()
        .partition::<Vec<_>, _>(|(_, i)| i.kind == Kind::Note);
    if notes.is_empty() {
        return Ok(false);
    }
    // How it all was, for good measure.
    let before: PathBuf = file.with_extension("ini.before-notes");
    if !before.exists() && file.exists() {
        std::fs::copy(file, &before)?;
    }
    let mut out = Store::default();
    out.items = notes;
    let to = file.with_file_name("notes-arrived.ini");
    let mut text = match std::fs::read_to_string(&to) {
        // Left before, and not fetched yet.
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    text.push_str(&out.to_text());
    let tmp = to.with_extension("ini.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &to)?;
    store.items = others;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_handed_over() {
        let dir = std::env::temp_dir().join(format!("crow-gadgets-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("gadgets.ini");
        let old = "[note]\ntext = one\ncolor = pink\n[clock]\nface = night\n[note]\ntext = two\n";
        std::fs::write(&file, old).unwrap();
        let mut s = Store::parse(old);
        assert!(leave(&mut s, &file).unwrap());
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].1.kind, Kind::Clock);
        // More of them come, before those were fetched.
        let mut more = Store::parse("[note]\ntext = three\n");
        assert!(leave(&mut more, &file).unwrap());
        let left = std::fs::read_to_string(dir.join("notes-arrived.ini")).unwrap();
        let left = Store::parse(&left);
        let texts: Vec<_> = left
            .items
            .iter()
            .filter_map(|(_, i)| i.opts.get("text"))
            .collect();
        assert_eq!(texts, ["one", "two", "three"]);
        assert_eq!(left.items[0].1.opts.get("color"), Some("pink"));
        // As it all was, is kept.
        let before = std::fs::read_to_string(dir.join("gadgets.ini.before-notes")).unwrap();
        assert_eq!(before, old);
        assert!(!leave(&mut s, &file).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
