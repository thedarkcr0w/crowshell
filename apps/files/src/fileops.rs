//! File operations, and undoing them.
//!
//! What they do is [`crate::transfer`]'s. Each one posts the window when it finishes, with what
//! there is at the destination that wasn't, which is what an undo has to take back.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::files::FileOp;
use crow_win32::{Win, copying, recycle};

use crate::transfer::{self, Task, Thrown, What};

/// What a job does: a file operation, or one on Recycle Bin items (their `items` are the
/// shell parsing names from `recycle::list`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    File(FileOp),
    /// Put recycled items back where they came from.
    Restore,
    /// Delete recycled items for good.
    Purge,
    /// Empty the whole Recycle Bin (`items` is empty).
    Empty,
    /// Extract an archive, or things in it, into `dest` (made when it isn't there).
    Extract,
    /// Compress the items (from one folder) into a new .zip in `dest`.
    Compress,
    /// Into the .zip `dest` (or a folder in it).
    AddTo,
    /// Delete things in a .zip.
    TakeOut,
    /// Something in a .zip (`items[0]`) gets another path (`dest`).
    RenameIn,
}

impl Op {
    /// Whether things go to the Recycle Bin, or leave it.
    pub fn about_the_bin(self) -> bool {
        use Op::*;
        matches!(self, Restore | Purge | Empty | File(FileOp::Recycle))
    }
}

impl From<FileOp> for Op {
    fn from(f: FileOp) -> Self {
        Op::File(f)
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub op: Op,
    pub items: Vec<PathBuf>,
    /// The destination folder of a copy or move.
    pub dest: Option<PathBuf>,
    /// Whether finishing it adds an undo step (false for a job that is itself an undo).
    pub record: bool,
}

pub struct Done {
    pub job: Job,
    /// `Ok(false)`: cancelled (in part) by the user.
    pub result: Result<bool, String>,
    /// Entries that appeared in the destination.
    pub created: Vec<PathBuf>,
    /// How many things were left as they were.
    pub skipped: u64,
    /// What went to the Recycle Bin.
    pub thrown: Thrown,
}

pub struct Ops {
    win: Win,
    msg: u32,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// Jobs submitted and not yet reported.
    pub busy: usize,
}

impl Ops {
    /// `msg` is posted to `win` after each job.
    pub fn start(win: Win, msg: u32) -> Self {
        let (tx, rx) = channel();
        Self {
            win,
            msg,
            tx,
            rx,
            busy: 0,
        }
    }

    /// `label` is what it is about: "Beach.jpg", "3 items".
    pub fn submit(&mut self, job: Job, label: String) {
        if job.items.is_empty() && job.op != Op::Empty {
            return;
        }
        let what = match job.op {
            Op::File(FileOp::Copy) => What::Copy,
            Op::File(FileOp::Move) => What::Move,
            Op::File(FileOp::Recycle) => What::Recycle,
            Op::File(FileOp::Delete) => What::Delete,
            Op::Purge => What::Purge,
            Op::Empty => What::Empty,
            Op::Extract => What::Unpack,
            Op::Compress => What::Pack,
            Op::AddTo => What::Add,
            Op::TakeOut => What::TakeOut,
            Op::RenameIn => What::RenameIn,
            Op::Restore => What::Restore,
        };
        self.busy += 1;
        let task = Task {
            what,
            items: job.items.clone(),
            dest: match (job.op, &job.dest) {
                (Op::Compress, Some(dir)) => Some(zip_name(&job.items, dir)),
                (_, dest) => dest.clone(),
            },
        };
        let (tx, win, msg) = (self.tx.clone(), self.win, self.msg);
        transfer::submit(task, label, move |o| {
            let done = Done {
                job,
                result: Ok(!o.stopped),
                created: o.created,
                skipped: o.skipped + o.links,
                thrown: o.thrown,
            };
            if tx.send(done).is_ok() {
                win.post(msg, 0, 0);
            }
        });
    }

    /// Finished jobs, oldest first.
    pub fn take(&mut self) -> Vec<Done> {
        let v: Vec<Done> = self.rx.try_iter().collect();
        self.busy = self.busy.saturating_sub(v.len());
        v
    }
}

/// One step Ctrl+Z can take back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// Several at once: what each was called, and is now.
    Renames(Vec<(PathBuf, PathBuf)>),
    /// A new folder: recycled by the undo.
    Created(PathBuf),
    /// Copies: recycled by the undo.
    Copied(Vec<PathBuf>),
    /// Items sent to the Recycle Bin: restored by the undo. Those that were deleted for good
    /// instead are told of.
    Recycled(Thrown),
    /// Moved items (where they are now) and the folder they came from.
    Moved {
        items: Vec<PathBuf>,
        back_to: PathBuf,
    },
}

impl Undo {
    /// The undo step for a finished job, when it can be undone. A move is undone only when
    /// every item came from one folder (the usual case: one selection, one paste).
    pub fn for_done(d: &Done) -> Option<Undo> {
        if d.job.record && d.job.op == Op::File(FileOp::Recycle) {
            let any = !d.thrown.items.is_empty() || d.thrown.for_good > 0;
            return any.then(|| Undo::Recycled(d.thrown.clone()));
        }
        if !d.job.record || d.created.is_empty() || d.result.is_err() {
            return None;
        }
        match d.job.op {
            Op::File(FileOp::Copy) | Op::Extract | Op::Compress => {
                Some(Undo::Copied(d.created.clone()))
            }
            // They were held for a moment only, and are nowhere else ([`crate::held`]).
            Op::File(FileOp::Move) if d.job.items.iter().all(|p| crate::archive::is_ours(p)) => {
                Some(Undo::Copied(d.created.clone()))
            }
            Op::File(FileOp::Move) => {
                let mut parents = d.job.items.iter().filter_map(|p| p.parent());
                let first = parents.next()?.to_path_buf();
                parents.all(|p| p == first).then(|| Undo::Moved {
                    items: d.created.clone(),
                    back_to: first,
                })
            }
            _ => None,
        }
    }

    /// What undoing it is called.
    pub fn name(&self) -> String {
        let n = |v: &[PathBuf]| match v {
            [one] => file_name(one),
            all => format!("{} items", all.len()),
        };
        match self {
            Undo::Rename { to, .. } => format!("Undo renaming {}", file_name(to)),
            Undo::Renames(v) => format!("Undo renaming {} items", v.len()),
            Undo::Created(p) => format!("Undo making {}", file_name(p)),
            Undo::Copied(v) => format!("Undo copying {}", n(v)),
            Undo::Recycled(t) => match t.items.as_slice() {
                [(one, _)] => format!("Undo deleting {}", file_name(one)),
                [] => "Undo deleting".into(),
                all => format!("Undo deleting {} items", all.len()),
            },
            Undo::Moved { items, .. } => format!("Undo moving {}", n(items)),
        }
    }

    /// What the status bar says before undoing it.
    pub fn describe(&self) -> String {
        let items = |k: u64| match k {
            1 => "1 item".to_string(),
            k => format!("{k} items"),
        };
        let n = |v: &[PathBuf]| items(v.len() as u64);
        match self {
            Undo::Rename { to, from } => {
                format!("Renamed {} back to {}", file_name(to), file_name(from))
            }
            Undo::Renames(v) => format!("Renamed {} back", items(v.len() as u64)),
            Undo::Created(p) => format!("Removed {}", file_name(p)),
            Undo::Copied(v) => format!("Removed the copied {}", n(v)),
            Undo::Recycled(t) => {
                let of = items(t.items.len() as u64);
                match (t.items.len(), t.for_good) {
                    (0, _) => "That was deleted for good: it can't be brought back".into(),
                    (_, 0) => format!("Restored {of} from the Recycle Bin"),
                    (_, k) => format!(
                        "Restored {of} from the Recycle Bin; {} had been deleted for good",
                        items(k)
                    ),
                }
            }
            Undo::Moved { items, back_to } => {
                format!("Moved {} back to {}", n(items), back_to.display())
            }
        }
    }
}

/// The Recycle Bin entries (parsing names) for what went there: the one Windows named, else
/// the newest entry with its name that was deleted from its folder at that time. Never one
/// that was there before, or came later (pure; unit tested).
pub fn pick_recycled(bin: &[recycle::Recycled], thrown: &Thrown) -> Vec<PathBuf> {
    // Their times are whole seconds.
    const ROOM: u64 = 2 * 10_000_000;
    let when = thrown.when.0.saturating_sub(ROOM)..=thrown.when.1.saturating_add(ROOM);
    let then = |r: &recycle::Recycled| {
        let t = r.deleted.and_then(|t| u64::try_from(t).ok());
        t.is_some_and(|t| when.contains(&t))
    };
    thrown
        .items
        .iter()
        .filter_map(|(o, named)| {
            let named = named.as_deref();
            if let Some(r) = bin
                .iter()
                .find(|r| named.is_some_and(|n| r.parsing.eq_ignore_ascii_case(n)))
            {
                return Some(PathBuf::from(&r.parsing));
            }
            let name = o.file_name()?.to_string_lossy().into_owned();
            let parent = o.parent()?.to_string_lossy().into_owned();
            bin.iter()
                .filter(|r| {
                    then(r)
                        && r.file().eq_ignore_ascii_case(&name)
                        && r.from.as_deref().is_some_and(|f| {
                            f.trim_end_matches('\\')
                                .eq_ignore_ascii_case(parent.trim_end_matches('\\'))
                        })
                })
                .max_by_key(|r| r.deleted.unwrap_or(0))
                .map(|r| PathBuf::from(&r.parsing))
        })
        .collect()
}

/// A name not yet used in `dir`: "stem.ext", then "stem (2).ext" and so on (pure but for the
/// existence checks).
pub fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let name = |n: u32| {
        let s = if n == 1 {
            stem.to_string()
        } else {
            format!("{stem} ({n})")
        };
        if ext.is_empty() {
            s
        } else {
            format!("{s}.{ext}")
        }
    };
    (1..)
        .map(|n| dir.join(name(n)))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(stem))
}

/// What a ZIP file of these things is called.
fn zip_name(items: &[PathBuf], dir: &Path) -> PathBuf {
    let stem = match items {
        [one] if one.is_dir() => file_name(one),
        [one] => one
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name(one)),
        _ => "Archive".into(),
    };
    unique(dir, &stem, "zip")
}

/// The folder an archive is extracted to: named after it, next to it.
pub fn folder_for(archive: &Path) -> PathBuf {
    let name = file_name(archive);
    let stem = name
        .rfind('.')
        .filter(|i| *i > 0)
        .map_or(&*name, |i| &name[..i]);
    // "a.tar.gz"
    let lower = stem.to_lowercase();
    let stem = match lower.strip_suffix(".tar") {
        Some(s) if !s.is_empty() => &stem[..s.len()],
        _ => stem,
    };
    // No folder is to be called "a.".
    let stem = match stem.trim_end_matches([' ', '.']) {
        "" => stem,
        s => s,
    };
    unique(archive.parent().unwrap_or(archive), stem, "")
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// Gives a file or folder another name in its folder. What has that name already stays: then
/// it fails ([`copying::exists`]). (`std::fs::rename` would put it in the other one's place.)
pub fn rename(from: &Path, to: &Path) -> crow_win32::Result<()> {
    copying::rename(from, to, false)
}

/// Why a name cannot be used for a file, if it cannot (Windows' rules).
pub fn bad_name(name: &str) -> Option<&'static str> {
    let t = name.trim_end_matches([' ', '.']);
    if t.is_empty() {
        return Some("A name can't be empty");
    }
    if name
        .chars()
        .any(|c| "\\/:*?\"<>|".contains(c) || (c as u32) < 32)
    {
        return Some("A name can't contain \\ / : * ? \" < > |");
    }
    let stem = t.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    reserved.then_some("That name is reserved by Windows")
}

#[cfg(test)]
mod tests {
    use super::{Done, Job, Thrown, Undo, bad_name};
    use crow_win32::files::FileOp;
    use std::path::PathBuf;

    fn done(op: FileOp, items: &[&str], created: &[&str]) -> Done {
        Done {
            job: Job {
                op: op.into(),
                items: items.iter().map(PathBuf::from).collect(),
                dest: Some(PathBuf::from(r"D:\dest")),
                record: true,
            },
            result: Ok(true),
            created: created.iter().map(PathBuf::from).collect(),
            skipped: 0,
            thrown: Thrown::default(),
        }
    }

    #[test]
    fn copies_and_moves_from_one_folder_can_be_undone() {
        let c = done(FileOp::Copy, &[r"C:\a\x.txt"], &[r"D:\dest\x.txt"]);
        assert_eq!(
            Undo::for_done(&c),
            Some(Undo::Copied(vec![PathBuf::from(r"D:\dest\x.txt")]))
        );
        let m = done(
            FileOp::Move,
            &[r"C:\a\x.txt", r"C:\a\y.txt"],
            &[r"D:\dest\x.txt", r"D:\dest\y.txt"],
        );
        assert!(
            matches!(Undo::for_done(&m), Some(Undo::Moved { back_to, .. }) if back_to.as_path() == std::path::Path::new(r"C:\a"))
        );
        // From two folders: not undoable.
        let m2 = done(
            FileOp::Move,
            &[r"C:\a\x.txt", r"C:\b\y.txt"],
            &[r"D:\dest\x.txt"],
        );
        assert_eq!(Undo::for_done(&m2), None);
        // Nothing created (cancelled, or all skipped): nothing to undo.
        assert_eq!(Undo::for_done(&done(FileOp::Copy, &[r"C:\a\x"], &[])), None);
        // What was deleted for good is no step back to something else.
        let mut gone = done(FileOp::Recycle, &[r"C:\a\x"], &[]);
        assert_eq!(Undo::for_done(&gone), None);
        gone.thrown.for_good = 1;
        let u = Undo::for_done(&gone).unwrap();
        assert!(u.describe().contains("for good"), "{}", u.describe());
        gone.thrown.items.push((PathBuf::from(r"C:\a\x"), None));
        let u = Undo::for_done(&gone).unwrap();
        assert!(u.describe().starts_with("Restored 1 item"));
        // An undo job does not record another undo.
        let mut u = done(FileOp::Copy, &[r"C:\a\x"], &[r"D:\dest\x"]);
        u.job.record = false;
        assert_eq!(Undo::for_done(&u), None);
    }

    #[test]
    fn archives_get_folders_and_names() {
        use super::{folder_for, zip_name};
        use std::path::Path;
        let d = std::env::temp_dir().join(format!("crow-zip-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a")).unwrap();
        assert_eq!(folder_for(&d.join("b.tar.gz")), d.join("b"));
        assert_eq!(folder_for(&d.join("a.zip")), d.join("a (2)"));
        assert_eq!(folder_for(Path::new(r"C:\x\.zip")), Path::new(r"C:\x\.zip"));
        assert_eq!(folder_for(&d.join("odd. .zip")), d.join("odd"));
        assert_eq!(zip_name(&[d.join("a")], &d), d.join("a.zip"));
        assert_eq!(zip_name(&[d.join("x.txt")], &d), d.join("x.zip"));
        assert_eq!(
            zip_name(&[d.join("x"), d.join("y")], &d),
            d.join("Archive.zip")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn recycled_items_are_found_by_name_and_folder() {
        use crow_win32::recycle::Recycled;
        let r = |name: &str, from: &str, deleted: i64, parsing: &str| Recycled {
            name: name.into(),
            parsing: parsing.into(),
            from: Some(from.into()),
            deleted: Some(deleted),
            size: None,
            is_dir: false,
        };
        let bin = vec![
            r("a.txt", r"C:\x", 10, r"C:\$R\1"),
            r("a.txt", r"C:\x", 20, r"C:\$R\2"),
            r("a.txt", r"C:\y", 30, r"C:\$R\3"),
            r("B.txt", r"C:\X\", 5, r"C:\$R\4"),
        ];
        const S: u64 = 10_000_000;
        let pick = |bin: &[Recycled], items: &[(&str, Option<&str>)], from: u64, to: u64| {
            let items = items.iter();
            let t = Thrown {
                items: items
                    .map(|(p, n)| (p.into(), n.map(str::to_string)))
                    .collect(),
                when: (from, to),
                for_good: 0,
            };
            super::pick_recycled(bin, &t)
        };
        let plain = [
            (r"C:\x\a.txt", None),
            (r"c:\x\b.txt", None),
            (r"C:\z\q", None),
        ];
        let got = pick(&bin, &plain, 0, 100 * S);
        assert_eq!(got, [PathBuf::from(r"C:\$R\2"), PathBuf::from(r"C:\$R\4")]);
        // Not the one of before, nor one that came after.
        let at = |s: u64, n: &str| r("a.txt", r"C:\x", (s * S) as i64, n);
        let bin2 = [at(100, "old"), at(200, "ours"), at(300, "later")];
        let one = [(r"C:\x\a.txt", None)];
        assert_eq!(pick(&bin2, &one, 200 * S, 201 * S), [PathBuf::from("ours")]);
        assert!(pick(&bin2[..1], &one, 200 * S, 201 * S).is_empty());
        // Windows said which one it is.
        let named = [(r"C:\x\a.txt", Some("LATER"))];
        assert_eq!(pick(&bin2, &named, 0, 0), [PathBuf::from("later")]);
        // Windows shows a shortcut without its extension.
        let bin = [r("Brave", r"C:\x", 1, r"C:\$R\$R0XEERD.lnk")];
        let got = pick(&bin, &[(r"C:\x\Brave.lnk", None)], 0, 1);
        assert_eq!(got, [PathBuf::from(r"C:\$R\$R0XEERD.lnk")]);
    }

    /// Undoing a rename, too, when there is a new file of the old name by now.
    #[test]
    fn renaming_never_replaces() {
        let d = std::env::temp_dir().join(format!("crow-rename-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("ä.txt"), d.join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let e = super::rename(&a, &b).unwrap_err();
        assert!(crow_win32::copying::exists(&e));
        assert_eq!(std::fs::read(&a).unwrap(), b"a");
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        // The same name in another case is not taken.
        super::rename(&a, &d.join("Ä.TXT")).unwrap();
        let all = std::fs::read_dir(&d).unwrap().flatten();
        assert!(all.map(|e| e.file_name()).any(|n| n == "Ä.TXT"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn windows_name_rules() {
        assert!(bad_name("report.pdf").is_none());
        assert!(bad_name("  ").is_some());
        assert!(bad_name("a:b").is_some());
        assert!(bad_name("what?").is_some());
        assert!(bad_name("CON").is_some());
        assert!(bad_name("con.txt").is_some());
        assert!(bad_name("COM1").is_some());
        assert!(bad_name("COMPUTER").is_none());
        assert!(bad_name("...").is_some());
    }
}
