//! Folder contents: reading, sorting, filtering and the text shown per column.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crow_win32::fileinfo;
pub use crow_win32::files::natural;

use crate::options::Group;

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
/// 100 ns intervals between 1601-01-01 (file time epoch) and 1970-01-01.
const UNIX_TO_FILETIME: u64 = 116_444_736_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Bytes; `None` for folders.
    pub size: Option<u64>,
    /// Last write as a file time (100 ns since 1601, UTC).
    pub modified: Option<u64>,
    pub created: Option<u64>,
    pub opened: Option<u64>,
    /// `FILE_ATTRIBUTE_*`.
    pub attrs: u32,
    pub hidden: bool,
}

impl Entry {
    /// The name in lowercase, which lists are sorted and searched by.
    pub fn lower(&self) -> String {
        self.name.to_lowercase()
    }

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

/// What is in a column, and what the list can be sorted by.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sort {
    Name,
    Modified,
    Type,
    Size,
    Created,
    Opened,
    Attributes,
    Dimensions,
    Length,
    Owner,
}

impl Sort {
    /// All of them but the name, which is always there.
    pub const COLUMNS: [Sort; 9] = [
        Sort::Modified,
        Sort::Type,
        Sort::Size,
        Sort::Created,
        Sort::Opened,
        Sort::Attributes,
        Sort::Dimensions,
        Sort::Length,
        Sort::Owner,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::Modified => "Date modified",
            Sort::Type => "Type",
            Sort::Size => "Size",
            Sort::Created => "Date created",
            Sort::Opened => "Last opened",
            Sort::Attributes => "Attributes",
            Sort::Dimensions => "Dimensions",
            Sort::Length => "Length",
            Sort::Owner => "Owner",
        }
    }

    pub fn named(title: &str) -> Option<Self> {
        let mut all = Self::COLUMNS.into_iter();
        all.find(|c| c.title() == title)
    }

    /// It takes a moment to find out ([`crate::facts`]).
    pub fn slow(self) -> bool {
        matches!(self, Sort::Dimensions | Sort::Length | Sort::Owner)
    }

    pub fn width(self) -> f32 {
        match self {
            Sort::Modified | Sort::Created | Sort::Opened | Sort::Type => 170.0,
            Sort::Attributes | Sort::Length => 90.0,
            Sort::Dimensions | Sort::Owner => 120.0,
            Sort::Name | Sort::Size => 100.0,
        }
    }
}

/// Reads a folder. Entries that cannot be read (permissions) are skipped; hidden and system
/// entries are left out unless `show_hidden`.
pub fn read(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    // Of a folder "x.", Windows would show what is in "x".
    let odd = fileinfo::is_odd(dir);
    let read = match odd {
        true => std::fs::read_dir(fileinfo::long(dir)),
        false => std::fs::read_dir(dir),
    };
    for e in read? {
        let Ok(e) = e else { continue };
        let Ok(meta) = e.metadata() else { continue };
        let attrs = meta.file_attributes();
        let hidden = attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0;
        if hidden && !show_hidden {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        // A file that is still being copied. (One that isn't any more was left by a program
        // that ended in the middle: it is shown, so that it can be deleted.)
        if name.ends_with(crate::transfer::PART)
            && !show_hidden
            && crate::transfer::is_at_work(&name)
        {
            continue;
        }
        let is_dir = meta.is_dir();
        let mut path = match odd {
            true => dir.join(e.file_name()),
            false => e.path(),
        };
        path.shrink_to_fit();
        out.push(Entry {
            name,
            path,
            is_dir,
            size: (!is_dir).then_some(meta.len()),
            modified: meta.modified().ok().and_then(|t| {
                let since = t.duration_since(std::time::UNIX_EPOCH).ok()?;
                Some(since.as_nanos() as u64 / 100 + UNIX_TO_FILETIME)
            }),
            created: Some(meta.creation_time()).filter(|t| *t > 0),
            opened: Some(meta.last_access_time()).filter(|t| *t > 0),
            attrs,
            hidden,
        });
    }
    // There may be very many.
    out.shrink_to_fit();
    Ok(out)
}

/// How a list is put in order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Order {
    pub sort: Sort,
    pub descending: bool,
    pub folders_first: bool,
    pub group: Group,
}

/// The group an entry is in: which comes first, and what it is called.
pub fn group_of(e: &Entry, group: Group, kind: &str, now: u64) -> (i64, String) {
    const DAY: u64 = 864_000_000_000;
    match group {
        Group::Off => (0, String::new()),
        Group::Name => {
            let c = e.name.chars().next().unwrap_or(' ');
            match c.to_uppercase().next() {
                Some(c) if c.is_alphabetic() => (c as i64, c.to_string()),
                Some(c) if c.is_ascii_digit() => (1, "0 to 9".into()),
                _ => (2, "Other".into()),
            }
        }
        Group::Type => (i64::from(!e.is_dir), kind.to_string()),
        Group::Changed => {
            let Some(t) = e.modified else {
                return (9, "Unknown".into());
            };
            // Days that begin at midnight here.
            let day = |t: u64| {
                let l = crow_win32::clock::from_file_time(t)?;
                let minutes = u64::from(l.hour()) * 60 + u64::from(l.minute());
                Some(t.saturating_sub(minutes * 600_000_000))
            };
            let (Some(today), Some(then)) = (day(now), day(t)) else {
                return (9, "Unknown".into());
            };
            // Half a day for the hour that summer time adds or takes.
            let ago = (today + DAY / 2).saturating_sub(then) / DAY;
            let names = [
                (0, "Today"),
                (1, "Yesterday"),
                (6, "Earlier this week"),
                (13, "Last week"),
                (31, "This month or last"),
                (365, "This year or last"),
            ];
            match names.iter().enumerate().find(|(_, (n, _))| ago <= *n) {
                Some((i, (_, name))) => (i as i64, (*name).into()),
                None => (8, "A long time ago".into()),
            }
        }
        Group::Size => {
            if e.is_dir {
                return (-1, "Folders".into());
            }
            let sizes = [
                (0, "Empty"),
                (16 << 10, "Tiny (up to 16 KB)"),
                (1 << 20, "Small (up to 1 MB)"),
                (128 << 20, "Medium (up to 128 MB)"),
                (1 << 30, "Large (up to 1 GB)"),
            ];
            let n = e.size.unwrap_or(0);
            match sizes.iter().enumerate().find(|(_, (m, _))| n <= *m) {
                Some((i, (_, name))) => (i as i64, (*name).into()),
                None => (6, "Huge (over 1 GB)".into()),
            }
        }
    }
}

/// Indices of `entries`, in order. `text_of` gives what a column says of an entry, for those
/// that are sorted by that.
pub fn sorted(
    entries: &[Entry],
    order: &Order,
    text_of: impl Fn(&Entry, Sort) -> String,
) -> Vec<usize> {
    let lower: Vec<String> = entries.iter().map(Entry::lower).collect();
    let now = now();
    let groups: Vec<(i64, String)> = match order.group {
        Group::Off => Vec::new(),
        g => entries
            .iter()
            .map(|e| group_of(e, g, &text_of(e, Sort::Type), now))
            .collect(),
    };
    // What is compared many times is asked for once.
    let sizes: Vec<Option<u64>> = match order.sort {
        Sort::Size => entries
            .iter()
            // A folder whose size is known.
            .map(|e| e.size.or_else(|| text_of(e, Sort::Size).parse().ok()))
            .collect(),
        _ => Vec::new(),
    };
    let texts: Vec<String> = match order.sort {
        Sort::Name | Sort::Modified | Sort::Created | Sort::Opened | Sort::Size => Vec::new(),
        by => entries.iter().map(|e| text_of(e, by)).collect(),
    };
    let mut v: Vec<usize> = (0..entries.len()).collect();
    v.sort_by(|&a, &b| {
        let (ea, eb) = (&entries[a], &entries[b]);
        let grouped = match groups.as_slice() {
            [] => std::cmp::Ordering::Equal,
            g => g[a].cmp(&g[b]),
        };
        let folders_first = match order.folders_first {
            true => eb.is_dir.cmp(&ea.is_dir),
            false => std::cmp::Ordering::Equal,
        };
        let o = match order.sort {
            Sort::Name => natural(&lower[a], &lower[b]),
            Sort::Modified => ea.modified.cmp(&eb.modified),
            Sort::Created => ea.created.cmp(&eb.created),
            Sort::Opened => ea.opened.cmp(&eb.opened),
            Sort::Size => sizes[a].cmp(&sizes[b]),
            _ => natural(&texts[a], &texts[b]),
        };
        let o = if order.descending { o.reverse() } else { o };
        grouped
            .then(folders_first)
            .then(o)
            .then_with(|| natural(&lower[a], &lower[b]))
    });
    v
}

/// Those of `sorted` that match `query` ([`crate::query`]).
pub fn matching(entries: &[Entry], sorted: &[usize], query: &str) -> Vec<usize> {
    let q = crate::query::Query::new(query);
    if q.is_empty() {
        return sorted.to_vec();
    }
    let all = sorted.iter().copied();
    all.filter(|&i| q.finds(&entries[i])).collect()
}

/// Now, as a file time.
pub fn now() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| d.as_nanos() as u64 / 100 + UNIX_TO_FILETIME)
}

/// Explorer-style size: whole kilobytes, rounded up ("1 KB" for 1 byte), then MB, GB and TB.
pub fn size_text(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    if kb < 1024 * 10 {
        format!("{} KB", group(kb))
    } else if kb < 1024 * 1024 {
        format!("{:.1} MB", kb as f64 / 1024.0)
    } else if kb < 1 << 30 {
        format!("{:.2} GB", kb as f64 / 1_048_576.0)
    } else {
        format!("{:.2} TB", kb as f64 / 1_073_741_824.0)
    }
}

/// A number with separators ("1,234").
pub fn group(n: u64) -> String {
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

/// Where an entry that isn't there any more went: the one new entry that is like it in all
/// but its name, since a rename by another program keeps the size and the times; else where
/// it was. (Pure; unit tested.)
pub fn renamed(before: &[Entry], after: &[Entry], p: PathBuf) -> PathBuf {
    if after.iter().any(|e| e.path == p) {
        return p;
    }
    let Some(old) = before.iter().find(|e| e.path == p) else {
        return p;
    };
    let was: std::collections::HashSet<&PathBuf> = before.iter().map(|e| &e.path).collect();
    let mut like = after.iter().filter(|e| {
        let same = (e.is_dir, e.size, e.modified, e.created);
        !was.contains(&e.path) && same == (old.is_dir, old.size, old.modified, old.created)
    });
    match (like.next(), like.next()) {
        (Some(e), None) => e.path.clone(),
        _ => p,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_renamed_is_found() {
        let a = |n: &str, m| e(n, false, 3, m);
        let before = [a("a", 1), a("b", 2), a("c", 2)];
        let p = |n: &str| PathBuf::from(n);
        // Still there, or like none.
        assert_eq!(renamed(&before, &before, p("b")), p("b"));
        assert_eq!(renamed(&before, &[a("a", 1), a("x", 9)], p("b")), p("b"));
        assert_eq!(
            renamed(&before, &[a("a", 1), a("x", 2), a("c", 2)], p("b")),
            p("x")
        );
        // Two that are like it: which one isn't known.
        let after = [a("a", 1), a("x", 2), a("y", 2)];
        assert_eq!(renamed(&before, &after, p("b")), p("b"));
        // Nor is one that was there before.
        assert_eq!(renamed(&before, &[a("a", 1), a("c", 2)], p("b")), p("b"));
    }

    fn e(name: &str, dir: bool, size: u64, modified: u64) -> Entry {
        Entry {
            name: name.into(),
            path: PathBuf::from(name),
            is_dir: dir,
            size: (!dir).then_some(size),
            modified: Some(modified),
            ..Default::default()
        }
    }

    fn view(
        entries: &[Entry],
        query: &str,
        order: &Order,
        text_of: impl Fn(&Entry, Sort) -> String,
    ) -> Vec<usize> {
        matching(entries, &sorted(entries, order, text_of), query)
    }

    fn by(sort: Sort, descending: bool) -> Order {
        Order {
            sort,
            descending,
            folders_first: true,
            group: Group::Off,
        }
    }

    #[test]
    fn groups_and_folders_among_files() {
        let v = vec![
            e("b.txt", false, 5, 1),
            e("a", true, 0, 1),
            e("c.bin", false, 5 << 20, 1),
        ];
        let mut o = by(Sort::Name, true);
        o.folders_first = false;
        let names = |o: &Order| -> Vec<&str> {
            let all = view(&v, "", o, |_, _| String::new());
            all.into_iter().map(|i| v[i].name.as_str()).collect()
        };
        assert_eq!(names(&o), ["c.bin", "b.txt", "a"]);
        o.group = Group::Size;
        o.descending = false;
        assert_eq!(names(&o), ["a", "b.txt", "c.bin"]);
        let t = now();
        let of = |t2: u64| group_of(&e("x", false, 1, t2), Group::Changed, "", t).1;
        assert_eq!(of(t), "Today");
        const DAY: u64 = 864_000_000_000;
        assert_eq!(of(t - DAY), "Yesterday");
        assert_eq!(of(t - 1000 * DAY), "A long time ago");
        assert_eq!(group_of(&v[0], Group::Name, "", t).1, "B");
    }

    #[test]
    fn natural_order_and_folders_first() {
        let v = vec![
            e("file10.txt", false, 1, 1),
            e("file2.txt", false, 1, 1),
            e("Zeta", true, 0, 1),
            e("alpha", true, 0, 1),
        ];
        let order = view(&v, "", &by(Sort::Name, false), |_, _| String::new());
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
        let order = view(&v, "", &by(Sort::Size, true), |_, _| String::new());
        assert_eq!(v[order[0]].name, "dir");
        assert_eq!(v[order[1]].name, "big.bin");
        assert_eq!(
            view(&v, "BIG", &by(Sort::Name, false), |_, _| String::new()).len(),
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
        assert_eq!(size_text(2_000_170_250_240), "1.82 TB");
    }

    #[test]
    fn reads_a_real_folder() {
        let dir = std::env::temp_dir().join("crowshell-files-test");
        let _ = std::fs::create_dir_all(dir.join("sub"));
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        // A folder beside it, with a name Windows takes for this one's.
        let odd = dir.with_file_name("crowshell-files-test.");
        let _ = std::fs::create_dir(fileinfo::long(&odd));
        assert_eq!(read(&odd, false).unwrap(), []);
        std::fs::remove_dir(fileinfo::long(&odd)).unwrap();
        // What is being copied, and what was when a program ended.
        for pid in [std::process::id(), 3] {
            let name = format!("~{pid:x}-0-1f{}", crate::transfer::PART);
            std::fs::write(dir.join(name), b"half").unwrap();
        }
        let entries = read(&dir, false).unwrap();
        let parts = entries.iter().filter(|e| e.name.starts_with('~'));
        assert!(parts.map(|e| e.name.as_str()).eq(["~3-0-1f.crowpart"]));
        assert!(entries.iter().any(|e| e.name == "sub" && e.is_dir));
        assert!(
            entries
                .iter()
                .any(|e| e.name == "a.txt" && e.size == Some(5))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
