//! Copy, move, recycle and delete on a worker thread.
//!
//! The shell's copy engine (`crow_win32::files::perform`) shows Windows' own progress, conflict
//! and confirmation windows and runs its own message loop until it is done, so it must never
//! run inside a window handler (AGENTS: no modal loops in handlers). Jobs queue on one worker
//! with its own COM apartment, in order; each one posts the window when it finishes, with what
//! it created in the destination (the names there afterwards that were not there before), which
//! is what an undo has to take back.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::Win;
use crow_win32::files::{self, FileOp};
use crow_win32::recycle;

/// What a job does: a file operation, or one on Recycle Bin items (their `items` are the
/// shell parsing names from `recycle::list`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    File(FileOp),
    /// Put recycled items back where they came from.
    Restore,
    /// Delete recycled items for good (Windows asks first).
    Purge,
    /// Empty the whole Recycle Bin (Windows asks first; `items` is empty).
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
}

pub struct Ops {
    tx: Sender<Job>,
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
    /// Starts the worker; `msg` is posted to `win` after each job.
    pub fn start(win: Win, msg: u32) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel();
        let owner = win.hwnd();
        let spawned = std::thread::Builder::new()
            .name("files-ops".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                for job in jobs {
                    let before = job.dest.as_deref().map(names);
                    let parsing = || -> Vec<String> {
                        job.items
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect()
                    };
                    let result = match job.op {
                        Op::File(f) => {
                            files::perform(Some(owner), f, &job.items, job.dest.as_deref())
                                .map_err(|e| e.message())
                        }
                        Op::Restore => recycle::restore(Some(owner), &parsing())
                            .map(|()| true)
                            .map_err(|e| e.message()),
                        Op::Purge => recycle::delete(Some(owner), &parsing())
                            .map(|()| true)
                            .map_err(|e| e.message()),
                        Op::Empty => recycle::empty(Some(owner))
                            .map(|()| true)
                            .map_err(|e| e.message()),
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
                    if done
                        .send(Done {
                            job,
                            result,
                            created,
                        })
                        .is_err()
                    {
                        break;
                    }
                    win.post(msg, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("could not start the file operation worker: {e}");
        }
        Self { tx, rx, busy: 0 }
    }

    pub fn submit(&mut self, job: Job) {
        if (!job.items.is_empty() || job.op == Op::Empty) && self.tx.send(job).is_ok() {
            self.busy += 1;
        }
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
            Undo::Moved { items, back_to } => {
                format!("Moved {} back to {}", n(items), back_to.display())
            }
        }
    }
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
