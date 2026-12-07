//! Folder contents: reading, sorting, filtering and the text shown per column.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
/// 100 ns intervals between 1601-01-01 (file time epoch) and 1970-01-01.
const UNIX_TO_FILETIME: u64 = 116_444_736_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub name_lower: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Bytes; `None` for folders.
    pub size: Option<u64>,
    /// Last write as a file time (100 ns since 1601, UTC).
    pub modified: Option<u64>,
    pub hidden: bool,
}

impl Entry {
    /// Lowercase extension without the dot, or empty.
    pub fn ext(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        Path::new(&self.name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Name,
    Modified,
    Type,
    Size,
}

/// Reads a folder. Entries that cannot be read (permissions) are skipped; hidden and system
/// entries are left out unless `show_hidden`.
pub fn read(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        let Ok(meta) = e.metadata() else { continue };
        let attrs = meta.file_attributes();
        let hidden = attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0;
        if hidden && !show_hidden {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let is_dir = meta.is_dir();
        out.push(Entry {
            name_lower: name.to_lowercase(),
            name,
            path: e.path(),
            is_dir,
            size: (!is_dir).then_some(meta.len()),
            modified: meta.modified().ok().and_then(|t| {
                let since = t.duration_since(std::time::UNIX_EPOCH).ok()?;
                Some(since.as_nanos() as u64 / 100 + UNIX_TO_FILETIME)
            }),
            hidden,
        });
    }
    Ok(out)
}

/// Indices of `entries` matching `query` (substring of the name), sorted with folders first.
/// `type_of` gives the type text used by [`Sort::Type`].
pub fn view(
    entries: &[Entry],
    query: &str,
    sort: Sort,
    descending: bool,
    type_of: impl Fn(&Entry) -> String,
) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let mut v: Vec<usize> = (0..entries.len())
        .filter(|&i| q.is_empty() || entries[i].name_lower.contains(&q))
        .collect();
    v.sort_by(|&a, &b| {
        let (ea, eb) = (&entries[a], &entries[b]);
        let folders_first = eb.is_dir.cmp(&ea.is_dir);
        let o = match sort {
            Sort::Name => natural(&ea.name_lower, &eb.name_lower),
            Sort::Modified => ea.modified.cmp(&eb.modified),
            Sort::Type => type_of(ea).cmp(&type_of(eb)),
            Sort::Size => ea.size.cmp(&eb.size),
        };
        let o = if descending { o.reverse() } else { o };
        folders_first
            .then(o)
            .then_with(|| natural(&ea.name_lower, &eb.name_lower))
    });
    v
}

/// Compares names so that "file2" sorts before "file10", as Explorer does.
pub fn natural(a: &str, b: &str) -> core::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek(), b.peek()) {
            (None, None) => return core::cmp::Ordering::Equal,
            (None, Some(_)) => return core::cmp::Ordering::Less,
            (Some(_), None) => return core::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut core::iter::Peekable<core::str::Chars<'_>>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().filter(|c| c.is_ascii_digit()) {
                        n.push(*c);
                        it.next();
                    }
                    n
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != core::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.cmp(y);
                if o != core::cmp::Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Explorer-style size: whole kilobytes, rounded up ("1 KB" for 1 byte), then MB and GB.
pub fn size_text(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    if kb < 1024 * 10 {
        format!("{} KB", group(kb))
    } else if kb < 1024 * 1024 {
        format!("{:.1} MB", kb as f64 / 1024.0)
    } else {
        format!("{:.2} GB", kb as f64 / 1_048_576.0)
    }
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, dir: bool, size: u64, modified: u64) -> Entry {
        Entry {
            name: name.into(),
            name_lower: name.to_lowercase(),
            path: PathBuf::from(name),
            is_dir: dir,
            size: (!dir).then_some(size),
            modified: Some(modified),
            hidden: false,
        }
    }

    #[test]
    fn natural_order_and_folders_first() {
        let v = vec![
            e("file10.txt", false, 1, 1),
            e("file2.txt", false, 1, 1),
            e("Zeta", true, 0, 1),
            e("alpha", true, 0, 1),
        ];
        let order = view(&v, "", Sort::Name, false, |_| String::new());
        let names: Vec<&str> = order.iter().map(|&i| v[i].name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "file2.txt", "file10.txt"]);
    }

    #[test]
    fn size_sort_descending_keeps_folders_first_and_filters() {
        let v = vec![
            e("small.bin", false, 10, 1),
            e("big.bin", false, 9000, 1),
            e("dir", true, 0, 1),
        ];
        let order = view(&v, "", Sort::Size, true, |_| String::new());
        assert_eq!(v[order[0]].name, "dir");
        assert_eq!(v[order[1]].name, "big.bin");
        assert_eq!(
            view(&v, "BIG", Sort::Name, false, |_| String::new()).len(),
            1
        );
    }

    #[test]
    fn sizes_like_explorer() {
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(1024), "1 KB");
        assert_eq!(size_text(1025), "2 KB");
        assert_eq!(size_text(5 * 1024 * 1024), "5,120 KB");
        assert_eq!(size_text(50 * 1024 * 1024), "50.0 MB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn reads_a_real_folder() {
        let dir = std::env::temp_dir().join("crowshell-files-test");
        let _ = std::fs::create_dir_all(dir.join("sub"));
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        let entries = read(&dir, false).unwrap();
        assert!(entries.iter().any(|e| e.name == "sub" && e.is_dir));
        assert!(
            entries
                .iter()
                .any(|e| e.name == "a.txt" && e.size == Some(5))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
