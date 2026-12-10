//! What is not saved in a window, kept for the next time: the PC may go off, or the program.
//! Each window has a file of its own, `unsaved-N` in the program's folder, and one that is open
//! as long as the window is there (`unsaved-N.lock`), which says so to the others.

use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Draft {
    file: PathBuf,
    /// Goes up with each time it is kept or not needed any more: nothing older comes after.
    newest: Arc<Mutex<u64>>,
    _mine: Arc<std::fs::File>,
}

impl Draft {
    /// A window's, in a folder; `ending` is the files'.
    pub fn new(dir: &Path, ending: &str) -> Option<Self> {
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        std::fs::create_dir_all(dir).ok()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_nanos());
        let file = dir.join(format!("unsaved-{}-{now}.{ending}", std::process::id()));
        let mine = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(DELETE_ON_CLOSE)
            .open(file.with_extension("lock"))
            .ok()?;
        Some(Self {
            file,
            newest: Arc::default(),
            _mine: Arc::new(mine),
        })
    }

    /// Keeps it, as the `n`th: `write` writes the file.
    pub fn keep_with(&self, n: u64, write: impl FnOnce(&Path)) {
        let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        if *newest <= n {
            *newest = n;
            write(&self.file);
        }
    }

    pub fn keep(&self, n: u64, bytes: &[u8]) {
        self.keep_with(n, |p| {
            if let Err(e) = crow_win32::saving::whole_with(p, bytes) {
                eprintln!("not kept: {e}");
            }
        });
    }

    /// It is saved, or not wanted; what is kept as the `n`th or before comes too late.
    pub fn clear(&self, n: u64) {
        let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        *newest = n + 1;
        let _ = std::fs::remove_file(&self.file);
    }

    /// Takes over what was not saved in a window that is not there any more, if it can be
    /// read.
    pub fn take<T>(&self, read: impl Fn(&Path) -> Option<T>) -> Option<T> {
        let ending = self.file.extension()?;
        let all = std::fs::read_dir(self.file.parent()?).ok()?.flatten();
        for p in all.map(|e| e.path()) {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            if !name.starts_with("unsaved") || p.extension() != Some(ending) {
                continue;
            }
            match std::fs::File::open(p.with_extension("lock")) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => continue,
            }
            if let Some(t) = read(&p)
                && std::fs::rename(&p, &self.file).is_ok()
            {
                return Some(t);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_saved_stays() {
        let dir = std::env::temp_dir().join(format!("crow-draft-{}", std::process::id()));
        let read = |p: &Path| std::fs::read_to_string(p).ok().filter(|t| t != "broken");
        // Two windows; nobody takes what is theirs.
        let a = Draft::new(&dir, "x").unwrap();
        let b = Draft::new(&dir, "x").unwrap();
        a.keep(2, b"a");
        a.keep(1, b"older");
        b.keep(1, b"b");
        std::fs::write(dir.join("unsaved-1.y"), "another kind").unwrap();
        std::fs::write(dir.join("unsaved-2.x"), "broken").unwrap();
        let c = Draft::new(&dir, "x").unwrap();
        assert!(c.take(read).is_none());
        // Both are gone, one after it had been saved.
        b.clear(1);
        b.keep(1, b"late");
        drop((a, b));
        assert_eq!(c.take(read).as_deref(), Some("a"));
        // It is still there when that window goes too, until it is not needed any more.
        drop(c);
        let d = Draft::new(&dir, "x").unwrap();
        assert_eq!(d.take(read).as_deref(), Some("a"));
        d.clear(0);
        drop(d);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
