//! File operations, and undoing them.
//!
//! Copying, moving and deleting is [`crate::transfer`]'s. The others (putting back what is in
//! the Recycle Bin, zip files) queue on one worker with its own COM apartment, in order. Each
//! one posts the window when it finishes, with what there is at the destination that wasn't,
//! which is what an undo has to take back.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::Win;
use crow_win32::files::FileOp;
use crow_win32::recycle;

use crate::transfer::{self, Task, What};
use crate::worker::Worker;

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
    /// Extract a .zip (`items[0]`) into a new folder named after it in `dest`.
    Extract,
    /// Compress the items (from one folder) into a new .zip in `dest`.
    Compress,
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
}

pub struct Ops {
    jobs: Worker<Job>,
    win: Win,
    msg: u32,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// Jobs submitted and not yet reported.
    pub busy: usize,
}

fn names(dir: &Path) -> HashSet<OsString> {
    std::fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default()
}

impl Ops {
    /// `msg` is posted to `win` after each job.
    pub fn start(win: Win, msg: u32) -> Self {
        let (tx, rx) = channel();
        let done = tx.clone();
        let owner = win.hwnd();
        let jobs = Worker::new("files-ops", move |job: Job| {
            let before = job.dest.as_deref().map(names);
            let parsing = || -> Vec<String> {
                job.items
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect()
            };
            let result = match job.op {
                Op::Restore => recycle::restore(Some(owner), &parsing())
                    .map(|()| true)
                    .map_err(|e| e.message()),
                Op::File(_) | Op::Purge | Op::Empty => return, // `transfer`'s
                Op::Extract | Op::Compress => {
                    return_zip(job.op, &job.items, job.dest.as_deref()).map(|()| true)
                }
            };
            let created = match (&job.dest, before) {
                (Some(d), Some(before)) => {
                    let mut v: Vec<PathBuf> =
                        names(d).difference(&before).map(|n| d.join(n)).collect();
                    v.sort();
                    v
                }
                _ => Vec::new(),
            };
            let reported = done.send(Done {
                job,
                result,
                created,
                skipped: 0,
            });
            if reported.is_ok() {
                win.post(msg, 0, 0);
            }
        });
        Self {
            jobs,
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
            Op::Restore | Op::Extract | Op::Compress => {
                self.busy += usize::from(self.jobs.push(job));
                return;
            }
        };
        self.busy += 1;
        let task = Task {
            what,
            items: job.items.clone(),
            dest: job.dest.clone(),
        };
        let (tx, win, msg) = (self.tx.clone(), self.win, self.msg);
        transfer::submit(task, label, move |o| {
            let done = Done {
                job,
                result: Ok(!o.stopped),
                created: o.created,
                skipped: o.skipped + o.links,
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
    /// A new folder: recycled by the undo.
    Created(PathBuf),
    /// Copies: recycled by the undo.
    Copied(Vec<PathBuf>),
    /// Items sent to the Recycle Bin (where they were): restored by the undo.
    Recycled(Vec<PathBuf>),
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
        if d.job.record && d.job.op == Op::File(FileOp::Recycle) && matches!(d.result, Ok(true)) {
            return Some(Undo::Recycled(d.job.items.clone()));
        }
        if !d.job.record || d.created.is_empty() || d.result.is_err() {
            return None;
        }
        match d.job.op {
            Op::File(FileOp::Copy) | Op::Extract | Op::Compress => {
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
            Undo::Created(p) => format!("Undo making {}", file_name(p)),
            Undo::Copied(v) => format!("Undo copying {}", n(v)),
            Undo::Recycled(v) => format!("Undo deleting {}", n(v)),
            Undo::Moved { items, .. } => format!("Undo moving {}", n(items)),
        }
    }

    /// What the status bar says before undoing it.
    pub fn describe(&self) -> String {
        let n = |v: &[PathBuf]| match v.len() {
            1 => "1 item".to_string(),
            k => format!("{k} items"),
        };
        match self {
            Undo::Rename { to, from } => {
                format!("Renamed {} back to {}", file_name(to), file_name(from))
            }
            Undo::Created(p) => format!("Removed {}", file_name(p)),
            Undo::Copied(v) => format!("Removed the copied {}", n(v)),
            Undo::Recycled(v) => format!("Restored {} from the Recycle Bin", n(v)),
            Undo::Moved { items, back_to } => {
                format!("Moved {} back to {}", n(items), back_to.display())
            }
        }
    }
}

/// The Recycle Bin entries (parsing names) for items recycled from `originals`: for each, the
/// newest entry with its name that was deleted from its folder (pure; unit tested).
pub fn pick_recycled(bin: &[recycle::Recycled], originals: &[PathBuf]) -> Vec<PathBuf> {
    originals
        .iter()
        .filter_map(|o| {
            let name = o.file_name()?.to_string_lossy().into_owned();
            let parent = o.parent()?.to_string_lossy().into_owned();
            bin.iter()
                .filter(|r| {
                    r.name.eq_ignore_ascii_case(&name)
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

/// Extracts or makes a .zip with Windows' own `tar.exe` (bsdtar, in System32 since Windows 10
/// 1803): no window, no UI, so it is safe on the worker. `tar -a` picks zip from the ".zip"
/// name.
/// <https://learn.microsoft.com/en-us/virtualization/community/team-blog/2017/20171219-tar-and-curl-come-to-windows>
fn return_zip(op: Op, items: &[PathBuf], dest: Option<&Path>) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dest = dest.ok_or("no destination folder")?;
    let tar = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("tar.exe"))
        .filter(|p| p.is_file())
        .ok_or("Windows' tar.exe is missing")?;
    let mut cmd = std::process::Command::new(tar);
    cmd.creation_flags(CREATE_NO_WINDOW);
    match op {
        Op::Extract => {
            let zip = items.first().ok_or("nothing to extract")?;
            let stem = zip
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Extracted".into());
            let folder = unique(dest, &stem, "");
            std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
            cmd.arg("-x").arg("-f").arg(zip).arg("-C").arg(&folder);
        }
        _ => {
            let first = items.first().ok_or("nothing to compress")?;
            let parent = first.parent().ok_or("no folder")?;
            let stem = if items.len() == 1 {
                match first.is_dir() {
                    true => file_name(first),
                    false => first
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file_name(first)),
                }
            } else {
                "Archive".into()
            };
            let zip = unique(dest, &stem, "zip");
            cmd.arg("-a")
                .arg("-c")
                .arg("-f")
                .arg(&zip)
                .arg("-C")
                .arg(parent);
            for p in items {
                cmd.arg(p.file_name().ok_or("an item has no name")?);
            }
        }
    }
    let out = cmd
        .output()
        .map_err(|e| format!("couldn't run tar.exe: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err
            .lines()
            .next()
            .unwrap_or("tar.exe failed")
            .trim()
            .to_string())
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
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
    use super::{Done, Job, Undo, bad_name};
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
        // An undo job does not record another undo.
        let mut u = done(FileOp::Copy, &[r"C:\a\x"], &[r"D:\dest\x"]);
        u.job.record = false;
        assert_eq!(Undo::for_done(&u), None);
    }

    /// Compresses and extracts real files in a temp folder with tar.exe (no UI at all).
    #[test]
    fn zip_round_trip() {
        let root = std::env::temp_dir().join(format!("crow-zip-{}", std::process::id()));
        let src = root.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.txt"), b"alpha").unwrap();
        std::fs::write(src.join("sub").join("b.txt"), b"beta").unwrap();
        let items = vec![src.join("a.txt"), src.join("sub")];
        super::return_zip(super::Op::Compress, &items, Some(&root)).unwrap();
        let zip = root.join("Archive.zip");
        assert!(zip.is_file());
        super::return_zip(super::Op::Extract, std::slice::from_ref(&zip), Some(&root)).unwrap();
        assert_eq!(
            std::fs::read(root.join("Archive").join("a.txt")).unwrap(),
            b"alpha"
        );
        assert_eq!(
            std::fs::read(root.join("Archive").join("sub").join("b.txt")).unwrap(),
            b"beta"
        );
        // A second extract gets its own folder.
        super::return_zip(super::Op::Extract, std::slice::from_ref(&zip), Some(&root)).unwrap();
        assert!(root.join("Archive (2)").join("a.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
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
        let got = super::pick_recycled(
            &bin,
            &[
                PathBuf::from(r"C:\x\a.txt"),
                PathBuf::from(r"c:\x\b.txt"),
                PathBuf::from(r"C:\z\q"),
            ],
        );
        assert_eq!(got, [PathBuf::from(r"C:\$R\2"), PathBuf::from(r"C:\$R\4")]);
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
