//! Copying the pictures of a camera's card or a stick (`--import F:\`, which the dock starts
//! when one is put in and the user wants that): what is in its DCIM folder, or the pictures
//! that lie around on it, into Pictures\Imported\2026-12-10. The transfer window shows how it
//! goes and asks about names that are taken; nothing on the card changes.

use std::path::{Path, PathBuf};

use crow_win32::files::{self, Known};

use crate::transfer;

const PICTURES: [&str; 18] = [
    "jpg", "jpeg", "png", "heic", "heif", "gif", "bmp", "tif", "tiff", "webp", "dng", "cr2", "cr3",
    "nef", "arw", "mp4", "mov", "avi",
];

fn is_picture(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    ext.is_some_and(|e| PICTURES.contains(&e.as_str()))
}

/// What to copy from a drive: a camera's folders, or pictures at its top.
fn to_import(root: &Path) -> Vec<PathBuf> {
    let list = |dir: &Path| -> Vec<PathBuf> {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        all.map(|e| e.path()).collect()
    };
    let mut items = list(&root.join("DCIM"));
    // What cameras keep for themselves.
    items.retain(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_uppercase());
        name.is_some_and(|n| !n.starts_with('.') && n != "MISC")
    });
    if items.is_empty() {
        items = list(root);
        items.retain(|p| p.is_file() && is_picture(p));
    }
    items.sort();
    items
}

/// `--import DRIVE`.
pub fn run(root: &str) -> crow_win32::Result<()> {
    let root = Path::new(root);
    let items = to_import(root);
    let pictures = files::known_folder(Known::Pictures).map(PathBuf::from);
    let (Some(pictures), false) = (pictures, items.is_empty()) else {
        // Nothing to copy: what is there instead.
        return crow_win32::shell::open(&root.to_string_lossy());
    };
    let label = format!("Pictures from {}", root.display());
    copy(transfer::What::Copy, items, &pictures, label)
}

/// `--import-phone`: the pictures of the phones and cameras that are plugged in.
pub fn phones() -> crow_win32::Result<()> {
    let pictures = files::known_folder(Known::Pictures).map(PathBuf::from);
    let Some(pictures) = pictures else {
        return Err(crow_win32::Error::empty());
    };
    for (name, _) in crate::phone::all() {
        // One that was just plugged in may have to be unlocked first.
        let mut found = Vec::new();
        for _ in 0..30 {
            found = crate::phone::pictures(&name).unwrap_or_default();
            if !found.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        if found.is_empty() {
            crow_win32::shell::run(
                &crow_win32::elevated::this()?,
                &format!("\"{}\"", crate::phone::ROOT),
            )?;
            continue;
        }
        let label = format!("Pictures from {name}");
        copy(transfer::What::Unpack, found, &pictures, label)?;
    }
    Ok(())
}

/// Copies them into a folder of today's, and shows that.
fn copy(
    what: transfer::What,
    items: Vec<PathBuf>,
    pictures: &Path,
    label: String,
) -> crow_win32::Result<()> {
    let t = crow_win32::clock::now();
    let day = format!("{:04}-{:02}-{:02}", t.year(), t.month(), t.day());
    let dest = pictures.join("Imported").join(day);
    if let Err(e) = std::fs::create_dir_all(&dest) {
        eprintln!("{}: {e}", dest.display());
        return Err(crow_win32::Error::empty());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let task = transfer::Task {
        what,
        items,
        dest: Some(dest.clone()),
    };
    transfer::submit(task, label, move |o| {
        let _ = tx.send(!o.stopped);
    });
    transfer::finish();
    if rx.recv().unwrap_or(false) {
        crow_win32::shell::open(&dest.to_string_lossy())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_cameras_pictures() {
        let dir = std::env::temp_dir().join(format!("crow-import-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(r"DCIM\100CANON")).unwrap();
        std::fs::create_dir_all(dir.join(r"DCIM\MISC")).unwrap();
        std::fs::write(dir.join("loose.JPG"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(to_import(&dir), [dir.join(r"DCIM\100CANON")]);
        std::fs::remove_dir_all(dir.join("DCIM")).unwrap();
        assert_eq!(to_import(&dir), [dir.join("loose.JPG")]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(to_import(&dir).is_empty());
    }
}
