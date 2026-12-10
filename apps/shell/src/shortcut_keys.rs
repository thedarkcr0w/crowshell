//! The keys of shortcuts ("Shortcut key: Ctrl + Alt + N" in a shortcut's Properties), which
//! Explorer listens for where it is the shell: those of the shortcuts on the desktop and in
//! the Start menu. Looked for after the start and once an hour, on a thread.

use std::path::{Path, PathBuf};

use crow_win32::files::{Known, known_folder};
use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::{Win, shortcut};

use crate::App;

/// `WM_HOTKEY` ids.
const FIRST: i32 = 6000;
const MOST: usize = 100;

/// A shortcut's key, and the shortcut.
pub type Found = Vec<(u16, PathBuf)>;

pub struct Keys(Vec<(HotKey, u16, PathBuf)>);

impl Default for Keys {
    fn default() -> Self {
        Self(Vec::new())
    }
}

/// The modifiers and the key of a shortcut's key. (Pure; unit tested.)
fn parts(key: u16) -> (Mods, u32) {
    let with = key >> 8;
    let mods = Mods {
        shift: with & 1 != 0,
        ctrl: with & 2 != 0,
        alt: with & 4 != 0,
        win: false,
    };
    (mods, u32::from(key & 0xFF))
}

/// The shortcuts in a folder that have a key.
fn look_in(dir: &Path, depth: u32, out: &mut Found) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() && depth > 0 => look_in(&p, depth - 1, out),
            Ok(t)
                if t.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) =>
            {
                let key = shortcut::read(&p).map_or(0, |s| s.hotkey);
                if key & 0xFF != 0 && out.len() < MOST {
                    out.push((key, p));
                }
            }
            _ => {}
        }
    }
}

/// All of them. (A thread's.)
pub fn find() -> Found {
    let _com = crow_win32::com::init_sta();
    let mut out = Found::new();
    for (known, depth) in [
        (Known::Desktop, 0),
        (Known::PublicDesktop, 0),
        (Known::Programs, 4),
        (Known::CommonPrograms, 4),
    ] {
        if let Some(dir) = known_folder(known) {
            look_in(Path::new(&dir), depth, &mut out);
        }
    }
    out
}

impl App {
    /// Explorer does it while it runs.
    pub(crate) fn shortcut_keys_found(&mut self, win: Win, found: Found) {
        if self.explorer || self.measure.is_some() {
            self.shortcut_keys.0.clear();
            return;
        }
        let same = |k: &(HotKey, u16, PathBuf)| found.iter().any(|f| f.0 == k.1 && f.1 == k.2);
        if self.shortcut_keys.0.len() == found.len() && self.shortcut_keys.0.iter().all(same) {
            return;
        }
        self.shortcut_keys.0.clear();
        for (i, (key, lnk)) in found.into_iter().enumerate() {
            let (mods, vk) = parts(key);
            match HotKey::register(win, FIRST + i as i32, mods, vk) {
                Ok(h) => self.shortcut_keys.0.push((h, key, lnk)),
                Err(e) => eprintln!(
                    "{} of {} is taken: {e}",
                    shortcut::hotkey_text(key),
                    lnk.display()
                ),
            }
        }
    }

    /// A key that was pressed: whether it was one of them.
    pub(crate) fn shortcut_key(&mut self, id: usize) -> bool {
        let all = &self.shortcut_keys.0;
        let Some((_, _, lnk)) = all.iter().find(|k| k.0.id() as usize == id) else {
            return false;
        };
        let lnk = lnk.to_string_lossy();
        if let Err(e) = crow_win32::shell::open(&lnk) {
            crate::failed(&lnk, &e);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_taken_apart() {
        let key = shortcut::hotkey_of(u16::from(b'N'), true, false, true).unwrap();
        let (m, vk) = parts(key);
        assert_eq!(vk, u32::from(b'N'));
        assert!(m.ctrl && m.alt && !m.shift && !m.win);
        let (m, vk) = parts(0x0170);
        assert!(m.shift && !m.ctrl && vk == 0x70);
    }

    /// Reads only.
    #[test]
    fn this_pcs_shortcuts_can_be_read() {
        for (key, _) in find() {
            assert!(key & 0xFF != 0);
        }
    }
}
