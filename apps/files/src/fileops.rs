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
                        }
                        Op::Restore => recycle::restore(Some(owner), &parsing()).map(|()| true),
                        Op::Purge => recycle::delete(Some(owner), &parsing()).map(|()| true),
                        Op::Empty => recycle::empty(Some(owner)).map(|()| true),
                    }
                    .map_err(|e| e.message());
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
            Op::File(FileOp::Copy) => Some(Undo::Copied(d.created.clone())),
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
