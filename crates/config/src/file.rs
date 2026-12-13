//! Reading and writing the files of settings, so that they survive: a byte that is not UTF-8
//! (a file edited as ANSI text) costs that character and not every setting, and a file that
//! can't be read just now (another program has it) is not taken for one that isn't there,
//! which the next save would replace by the defaults.

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// Files that are there and could not be read.
static UNREAD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn unread(p: &Path, is: bool) {
    let mut all = UNREAD.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|x| x != p);
    if is {
        all.push(p.to_path_buf());
    }
}

/// The text of a file; `None` when there is none (or it can't be read, and then it is not
/// written by this program, either, until it is).
pub(crate) fn load(p: &Path) -> Option<String> {
    let mut tries = 0;
    let read = loop {
        match std::fs::read(p) {
            Err(e) if e.kind() != ErrorKind::NotFound && tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(15));
            }
            r => break r,
        }
    };
    let failed = matches!(&read, Err(e) if e.kind() != ErrorKind::NotFound);
    unread(p, failed && p.is_file());
    read.ok().map(|b| text(&b))
}

fn text(b: &[u8]) -> String {
    match b {
        [0xFF, 0xFE, rest @ ..] => {
            let units = rest.as_chunks::<2>().0.iter();
            let units: Vec<u16> = units.map(|c| u16::from_le_bytes(*c)).collect();
            String::from_utf16_lossy(&units)
        }
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// Writes a file so that it is either the old one or all of the new one.
pub(crate) fn save(p: &Path, text: &str) -> Result<()> {
    static N: AtomicU32 = AtomicU32::new(0);
    let lost = |all: &Vec<PathBuf>| all.iter().any(|x| x == p);
    if lost(&UNREAD.lock().unwrap_or_else(|e| e.into_inner())) {
        let why = format!("{} could not be read: it stays as it is", p.display());
        return Err(Error::other(why));
    }
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Of its own: another program may be saving, too.
    let n = N.fetch_add(1, Ordering::Relaxed);
    let new = p.with_extension(format!("{}-{n}.tmp", std::process::id()));
    // On the disk before it takes the old one's place: or a power failure could leave the
    // name pointing at a file that was never written (zeros, or nothing).
    let write = || -> Result<()> {
        let mut f = std::fs::File::create(&new)?;
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.sync_all()
    };
    let done = write().and_then(|()| std::fs::rename(&new, p));
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cant_be_read_is_not_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("crowshell-config-{}", std::process::id()));
        let p = dir.join("a.ini");
        assert_eq!(load(&p), None);
        save(&p, "one = 1\n").unwrap();
        assert_eq!(load(&p).as_deref(), Some("one = 1\n"));
        // Another program has it to itself.
        let other = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        assert_eq!(load(&p), None);
        drop(other);
        assert!(save(&p, "").is_err());
        assert_eq!(load(&p).as_deref(), Some("one = 1\n"));
        save(&p, "two = 2\n").unwrap();
        assert_eq!(load(&p).as_deref(), Some("two = 2\n"));
        // Nothing is left behind, and what is gone may be written again.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(load(&p), None);
        save(&p, "three = 3\n").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_of_any_kind_is_read() {
        assert_eq!(text("a = \u{FC}".as_bytes()), "a = \u{FC}");
        assert_eq!(text(b"\xEF\xBB\xBFa = 1"), "a = 1");
        assert_eq!(text(b"\xFF\xFEa\0=\x001\0"), "a=1");
        assert_eq!(text(b"a = \xFC\nb = 2"), "a = \u{FFFD}\nb = 2");
    }
}
