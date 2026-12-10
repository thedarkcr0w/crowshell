//! Files dragged out of an archive program (7-Zip, WinRAR). It unpacks them into the temp
//! folder, says where they are, and deletes them again as soon as the drop is done: by then
//! they have to be copied, or a program has to have said that it copies on a thread of its
//! own, which those can't be told ([1]; 7-Zip's own source says so in as many words). Files'
//! copying begins after the drop. So the drop gives them names of our own first, under which
//! they stay until the copying is done: a file has those at once, however big it is.
//!
//! [1]: <https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios#dragging-and-dropping-shell-objects-asynchronously>

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crow_win32::copying;
use crow_win32::dragdrop::Effect;
use crow_win32::fileinfo::long;

use crate::{archive, desk, is_recycle_bin, phone};

/// The program that is dragged from waits for this, and so does our window.
const PATIENCE: Duration = Duration::from_secs(3);

/// Files of ours that were somebody's: they are to go when they were copied.
pub struct Held {
    dir: PathBuf,
    /// Where they were. Those that were moved, and that nobody wants after all, go back.
    from: Vec<PathBuf>,
    moved: bool,
}

impl Held {
    /// What `items` of a job are: files that were held, if they were.
    pub fn of(items: &[PathBuf], from: Vec<PathBuf>, moved: bool) -> Option<Self> {
        let dir = items.first()?.parent()?.to_path_buf();
        let ours = !from.is_empty() && archive::is_ours(&dir);
        ours.then_some(Self { dir, from, moved })
    }

    /// Whether these are the items of a job.
    pub fn has(&self, items: &[PathBuf]) -> bool {
        items.first().and_then(|p| p.parent()) == Some(&self.dir)
    }

    /// The job is done.
    pub fn let_go(self) {
        if !self.moved {
            // Only other names of files that are somewhere else, too.
            let _ = std::fs::remove_dir_all(long(&self.dir));
            return;
        }
        for p in &self.from {
            if let Some(name) = p.file_name()
                && p.parent().is_some_and(Path::is_dir)
            {
                let _ = copying::rename(&self.dir.join(name), p, false);
            }
        }
        // What is left stays for a day ([`archive::tidy`]).
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Whether what is dropped on a folder is to be moved there.
pub fn moves(folder: &Path, effect: Effect) -> bool {
    let copied = phone::is_phone(folder)
        || archive::inside(folder)
        || is_recycle_bin(folder)
        || desk::is_special(folder);
    effect == Effect::Move && !copied
}

/// Where files are that may be gone in a moment; `None` when that isn't likely, or can't be
/// done. [`crow_win32::dragdrop::DropState::hold`].
pub fn hold(paths: &[PathBuf], folder: &Path, effect: Effect) -> Option<Vec<PathBuf>> {
    let temp = std::env::temp_dir();
    let there = |p: &PathBuf| {
        let mut up = p.ancestors().skip(1);
        up.any(|a| copying::same_file(a, &temp)) && !archive::is_ours(p)
    };
    if paths.is_empty() || !paths.iter().all(there) {
        return None;
    }
    let mut names = HashSet::new();
    let mut one = |p: &PathBuf| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        n.is_some_and(|n| names.insert(n))
    };
    if !paths.iter().all(&mut one) {
        return None;
    }
    let dir = archive::place_to_look().ok()?;
    match take(paths, &dir, moves(folder, effect)) {
        Some(v) => Some(v),
        None => {
            let _ = std::fs::remove_dir_all(long(&dir));
            None
        }
    }
}

fn take(paths: &[PathBuf], dir: &Path, moving: bool) -> Option<Vec<PathBuf>> {
    let until = Instant::now() + PATIENCE;
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        let to = dir.join(p.file_name()?);
        let done = match moving {
            true => copying::rename(p, &to, false).is_ok(),
            false => link(&long(p), &long(&to), until).is_ok(),
        };
        if !done {
            // All of them, or none.
            for (p, to) in paths.iter().zip(&out).filter(|_| moving) {
                let _ = copying::rename(to, p, false);
            }
            return None;
        }
        out.push(to);
    }
    Some(out)
}

/// Gives a file another name besides its own; a folder becomes one of such files.
fn link(from: &Path, to: &Path, until: Instant) -> std::io::Result<()> {
    if Instant::now() > until {
        return Err(std::io::ErrorKind::TimedOut.into());
    }
    let m = std::fs::symlink_metadata(from)?;
    if m.is_symlink() {
        return Ok(());
    }
    if !m.is_dir() {
        return std::fs::hard_link(from, to);
    }
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        link(&e.path(), &to.join(e.file_name()), until)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_stay_that_their_program_deletes() {
        let d = std::env::temp_dir().join(format!("7zE-crow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let dest = d.with_extension("dest");
        std::fs::create_dir_all(&dest).unwrap();
        for effect in [Effect::Copy, Effect::Move] {
            std::fs::create_dir_all(d.join("sub")).unwrap();
            std::fs::write(d.join("sub").join("a.txt"), "alpha").unwrap();
            std::fs::write(d.join("b.txt"), "beta").unwrap();
            let all = [d.join("sub"), d.join("b.txt")];
            let got = hold(&all, &dest, effect).unwrap();
            assert_eq!(d.join("b.txt").exists(), effect == Effect::Copy);
            // The other program is done with them.
            std::fs::remove_dir_all(&d).unwrap();
            assert_eq!(std::fs::read(got[0].join("a.txt")).unwrap(), b"alpha");
            assert_eq!(std::fs::read(&got[1]).unwrap(), b"beta");
            // They are held once only.
            assert_eq!(hold(&got, &dest, effect), None);
            let h = Held::of(&got, all.to_vec(), effect == Effect::Move).unwrap();
            assert!(h.has(&got) && !h.has(&all));
            let dir = h.dir.clone();
            h.let_go();
            assert_eq!(dir.exists(), effect == Effect::Move); // nobody took them
            let _ = std::fs::remove_dir_all(dir);
        }
        // Moved, and not wanted after all: back to where they were.
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("b.txt"), "beta").unwrap();
        let all = [d.join("b.txt")];
        let got = hold(&all, &dest, Effect::Move).unwrap();
        let h = Held::of(&got, all.to_vec(), true).unwrap();
        let dir = h.dir.clone();
        h.let_go();
        assert!(d.join("b.txt").exists() && !dir.exists());
        // What isn't in the temp folder, or not there at all.
        assert_eq!(
            hold(&[r"C:\Windows\notepad.exe".into()], &dest, Effect::Copy),
            None
        );
        assert_eq!(hold(&[d.join("none")], &dest, Effect::Copy), None);
        assert_eq!(Held::of(&all, Vec::new(), true).is_none(), true);
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&dest).unwrap();
    }
}
