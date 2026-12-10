//! Writing over a file of the user's so that it is never left cut short: into the file that is
//! there, for what Windows knows about it (permissions, links, when it was made) stays then.
//! The room the new text needs is taken first, and what is too much is cut off last.

use std::fs::OpenOptions;
use std::io::{BufWriter, Error, Result, Write};
use std::path::Path;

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
/// `write` is called twice, the first time only to see how much it is: when it fails then, or
/// when there is no room on the disk, the file stays as it was.
pub fn over<E: From<Error>>(
    path: &Path,
    write: impl Fn(&mut dyn Write) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut count = Count(0);
    write(&mut count)?;
    let is_new = !path.exists();
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let before = file.metadata()?.len();
    if count.0 > before
        && let Err(e) = file.set_len(count.0)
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
    out.get_ref().set_len(count.0)?;
    out.get_ref().sync_all()?;
    Ok(())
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
