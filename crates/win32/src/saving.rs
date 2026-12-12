//! Writing over a file of the user's so that it is never left cut short or half written: the
//! new contents go into a file beside it, which takes its place when it is whole, by Windows'
//! `ReplaceFileW`, so what Windows knows about the file stays (when it was made, permissions,
//! attributes, other streams such as where it was downloaded from).
//! <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew>
//!
//! Where that can't be done (a file with more than one name, a folder in which nothing can be
//! made, a file another program holds so that it can't be replaced) it is written into the
//! file that is there: the room the new text needs is taken first, and what is too much is
//! cut off last.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Error, Result, Write};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HANDLE, WIN32_ERROR};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle, REPLACEFILE_IGNORE_ACL_ERRORS,
    REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW,
};
use windows::core::PCWSTR;

/// Counts what would be written.
struct Count(u64);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        self.0 += b.len() as u64;
        Ok(b.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Puts what `write` writes in place of what is in a file, and returns when the disk has it.
/// `write` is called at least twice, the first time only to see how much it is: when it fails
/// then, or when there is no room on the disk, the file stays as it was.
pub fn over<E: From<Error>>(
    path: &Path,
    write: impl Fn(&mut dyn Write) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut count = Count(0);
    write(&mut count)?;
    match by_replacing(path, &write) {
        Some(r) => r,
        None => in_place(path, write, count.0),
    }
}

/// Writes the file whole beside `path`, and puts it in its place. `None`, and `path` as it was,
/// where that can't be done; an error, and `path` as it was, when it couldn't be written.
fn by_replacing<E: From<Error>>(
    path: &Path,
    write: &impl Fn(&mut dyn Write) -> std::result::Result<(), E>,
) -> Option<std::result::Result<(), E>> {
    // Only a file that is there, by one name: the others would keep what was there.
    match File::open(path).map(|f| links(&f)) {
        Ok(Some(1)) => {}
        _ => return None,
    }
    let (new, file) = free_beside(path, "new")?;
    let mut out = BufWriter::with_capacity(256 * 1024, file);
    let written = write(&mut out).and_then(|()| {
        out.flush()?;
        Ok(out.get_ref().sync_all()?)
    });
    drop(out);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&new);
        // What could not be written beside it would not be written into it either.
        return Some(Err(e));
    }
    if replace(path, &new).is_ok() {
        return Some(Ok(()));
    }
    let _ = std::fs::remove_file(&new);
    None
}

/// Puts `new`, a whole file written beside `path` (by another program, say Windows' picture
/// encoders), in its place, after the disk has it all: as [`over`] does where it can, else by
/// renaming it.
pub fn put(new: &Path, path: &Path) -> Result<()> {
    OpenOptions::new().write(true).open(new)?.sync_all()?;
    if path.exists() && replace(path, new).is_ok() {
        return Ok(());
    }
    std::fs::rename(new, path)
}

/// `ReplaceFileW`: an error, and both files where they were, when it can't be done.
fn replace(path: &Path, new: &Path) -> Result<()> {
    let old = free_name(path, "old").ok_or_else(|| Error::other("no name for the old one"))?;
    let (at, from, backup) = (wide(path), wide(new), wide(&old));
    let flags = REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS;
    // SAFETY: NUL-terminated paths that outlive the call; nothing is reserved.
    let r = unsafe {
        ReplaceFileW(
            PCWSTR(at.as_ptr()),
            PCWSTR(from.as_ptr()),
            PCWSTR(backup.as_ptr()),
            flags,
            None,
            None,
        )
    };
    match r {
        Ok(()) => {
            // The file as it was: what it had is in the new one now.
            if let Err(e) = std::fs::remove_file(&old) {
                eprintln!("{} stays: {e}", old.display());
            }
            Ok(())
        }
        Err(e) => {
            // The file that was there has the backup's name, and the new one couldn't take
            // its place: it gets its name back. (With a backup named, the other failures
            // leave both where they were.)
            if e.code() == WIN32_ERROR(1177).to_hresult() && !path.exists() {
                std::fs::rename(&old, path)?;
            }
            Err(Error::other(e.message()))
        }
    }
}

/// A name beside `path` for a file written to take its place, made there empty so that it is
/// nobody else's: two saves at once get two of them.
pub fn spare(path: &Path) -> Option<PathBuf> {
    free_beside(path, "new").map(|(p, _)| p)
}

/// The old way: into the file that is there.
fn in_place<E: From<Error>>(
    path: &Path,
    write: impl Fn(&mut dyn Write) -> std::result::Result<(), E>,
    size: u64,
) -> std::result::Result<(), E> {
    let is_new = !path.exists();
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let before = file.metadata()?.len();
    if size > before
        && let Err(e) = file.set_len(size)
    {
        let _ = file.set_len(before);
        drop(file);
        if is_new {
            let _ = std::fs::remove_file(path);
        }
        return Err(e.into());
    }
    let mut out = BufWriter::with_capacity(256 * 1024, file);
    write(&mut out)?;
    out.flush()?;
    out.get_ref().set_len(size)?;
    out.get_ref().sync_all()?;
    Ok(())
}

/// How many names a file has.
fn links(f: &File) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is the open file's, which outlives the call; the out-pointer is a
    // live local.
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.ok()?;
    Some(info.nNumberOfLinks)
}

/// A name beside `path` that is not taken: "photo.jpg.~crow-new", "photo.jpg.~crow-new2" ...
fn free_name(path: &Path, what: &str) -> Option<PathBuf> {
    let name = path.file_name()?.to_os_string();
    (1..100).find_map(|n| {
        let mut s = name.clone();
        s.push(format!(".~crow-{what}"));
        if n > 1 {
            s.push(n.to_string());
        }
        let p = path.with_file_name(s);
        (!p.exists()).then_some(p)
    })
}

/// A new file beside `path`, made by us (so none of the user's is ever written over).
fn free_beside(path: &Path, what: &str) -> Option<(PathBuf, File)> {
    (0..5).find_map(|_| {
        let p = free_name(path, what)?;
        let f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .ok()?;
        Some((p, f))
    })
}

fn wide(p: &Path) -> Vec<u16> {
    crate::fileinfo::long_wide(p)
}

/// The same for what is at hand already.
pub fn over_with(path: &Path, bytes: &[u8]) -> Result<()> {
    over(path, |f| f.write_all(bytes))
}

/// Writes a file of our own by way of another beside it (its ending is `.new`), so that there
/// is a whole one at any time, also when the power fails.
pub fn whole<E: From<Error>>(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let new = path.with_file_name(name);
    let mut f = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&new)?);
    let written = write(&mut f).and_then(|()| {
        f.flush()?;
        // Or it could be an empty one that takes the other's place.
        f.get_ref().sync_all()?;
        Ok(())
    });
    drop(f);
    let done = written.and_then(|()| Ok(std::fs::rename(&new, path)?));
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    done
}

/// The same for what is at hand already.
pub fn whole_with(path: &Path, bytes: &[u8]) -> Result<()> {
    whole(path, |f| f.write_all(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("crow-saving-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn longer_and_shorter() {
        let d = dir("over");
        let p = d.join("a.txt");
        for text in ["some text", "longer than the text before", "short", ""] {
            over_with(&p, text.as_bytes()).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn what_cannot_be_written_changes_nothing() {
        let d = dir("not");
        let p = d.join("a.txt");
        let fails = |f: &mut dyn Write| {
            f.write_all(b"half of")?;
            Err(Error::other("no"))
        };
        assert!(over(&p, fails).is_err());
        assert!(!p.exists());
        over_with(&p, b"what is there").unwrap();
        assert!(over(&p, fails).is_err());
        assert!(whole(&p, fails).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"what is there");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A photo of 2001, hidden, from the internet: so it stays, with nothing left beside it.
    #[test]
    fn what_windows_knows_of_it_stays() {
        use std::os::windows::fs::FileTimesExt;
        let d = dir("knows");
        let p = d.join("a.jpg");
        std::fs::write(&p, b"the photo as it was").unwrap();
        std::fs::write(
            d.join("a.jpg:Zone.Identifier"),
            b"[ZoneTransfer]\r\nZoneId=3\r\n",
        )
        .unwrap();
        let made = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let f = OpenOptions::new().write(true).open(&p).unwrap();
        f.set_times(std::fs::FileTimes::new().set_created(made))
            .unwrap();
        drop(f);
        let hidden = crate::fileinfo::HIDDEN | crate::fileinfo::SYSTEM;
        crate::fileinfo::set_attributes(&p, hidden, 0).unwrap();
        let id_before = file_id(&p);
        over_with(&p, b"the photo turned, and longer than it was").unwrap();
        assert_eq!(
            std::fs::read(&p).unwrap(),
            b"the photo turned, and longer than it was"
        );
        assert_ne!(file_id(&p), id_before, "a new file took its place");
        assert_eq!(std::fs::metadata(&p).unwrap().created().unwrap(), made);
        assert_eq!(crate::fileinfo::attributes(&p).unwrap() & hidden, hidden);
        assert!(
            std::fs::read(d.join("a.jpg:Zone.Identifier"))
                .unwrap()
                .starts_with(b"[ZoneTransfer]")
        );
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = crate::fileinfo::set_attributes(&p, 0, hidden);
        let _ = std::fs::remove_dir_all(d);
    }

    /// What fails while the new one is written leaves the file as it was, also where it fails
    /// only halfway the second time.
    #[test]
    fn a_failure_halfway_leaves_it_whole() {
        let d = dir("halfway");
        let p = d.join("song list.txt");
        std::fs::write(&p, "x".repeat(10_000)).unwrap();
        let calls = std::cell::Cell::new(0);
        let fails = |f: &mut dyn Write| {
            calls.set(calls.get() + 1);
            f.write_all(&[b'y'; 5_000])?;
            if calls.get() > 1 {
                return Err(Error::other("the share is gone"));
            }
            f.write_all(&[b'y'; 6_000])
        };
        assert!(over(&p, fails).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), [b'x'; 10_000]);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A file of two names is written into, so that both show the new text; one that may not
    /// be written to stays as it was.
    #[test]
    fn links_stay_and_read_only_stays() {
        let d = dir("links");
        let (a, b) = (d.join("a.txt"), d.join("b.txt"));
        std::fs::write(&a, b"one").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        over_with(&a, b"two, longer").unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"two, longer");
        let c = d.join("c.txt");
        std::fs::write(&c, b"kept").unwrap();
        crate::fileinfo::set_attributes(&c, crate::fileinfo::READ_ONLY, 0).unwrap();
        assert!(over_with(&c, b"not kept").is_err());
        assert_eq!(std::fs::read(&c).unwrap(), b"kept");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        let _ = crate::fileinfo::set_attributes(&c, 0, crate::fileinfo::READ_ONLY);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A file another program wrote beside it takes its place, keeping what it had; and where
    /// there was none, it is renamed.
    #[test]
    fn put_in_place() {
        let d = dir("put");
        let p = d.join("a.png");
        std::fs::write(&p, b"old").unwrap();
        crate::fileinfo::set_attributes(&p, crate::fileinfo::HIDDEN, 0).unwrap();
        // Two saves at once get names of their own.
        let (one, two) = (spare(&p).unwrap(), spare(&p).unwrap());
        assert!(one != two && one != p);
        let _ = (std::fs::remove_file(one), std::fs::remove_file(two));
        let new = spare(&p).unwrap();
        std::fs::write(&new, b"new").unwrap();
        put(&new, &p).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        assert_ne!(
            crate::fileinfo::attributes(&p).unwrap() & crate::fileinfo::HIDDEN,
            0
        );
        let q = d.join("b.png");
        let new = spare(&q).unwrap();
        std::fs::write(&new, b"first").unwrap();
        put(&new, &q).unwrap();
        assert_eq!(std::fs::read(&q).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        let _ = crate::fileinfo::set_attributes(&p, 0, crate::fileinfo::HIDDEN);
        let _ = std::fs::remove_dir_all(d);
    }

    fn file_id(p: &Path) -> u64 {
        let f = File::open(p).unwrap();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        use std::os::windows::io::AsRawHandle;
        // SAFETY: the open file's handle, and a live out-pointer.
        unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.unwrap();
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)
    }

    #[test]
    fn a_whole_one() {
        let d = dir("whole");
        let p = d.join("a.ini");
        whole_with(&p, b"one").unwrap();
        whole_with(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
