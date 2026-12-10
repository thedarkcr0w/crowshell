//! What takes a moment to find out about a file, for columns and the details strip: a
//! picture's dimensions, how long a song is, the owner, how big a folder is. Found out on a
//! worker, for what is in sight.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use crow_win32::{Win, fileinfo, security};

use crate::listing::Sort;
use crate::worker::Worker;

/// About which file, and what.
pub type Key = (PathBuf, Sort);

/// The worker, and what it found out.
type Finder = (Worker<Key>, Receiver<(Key, String)>);

pub struct Facts {
    known: HashMap<Key, String>,
    asked: HashSet<Key>,
    /// So many were found out since the list was put in order by them.
    unsorted: usize,
    worker: Option<Finder>,
}

/// Finds it out.
fn find(path: &Path, what: Sort) -> String {
    let property = |name| fileinfo::property(path, name);
    match what {
        Sort::Dimensions => property("System.Image.Dimensions").or_else(|| {
            let w = property("System.Video.FrameWidth")?;
            Some(format!("{w} x {}", property("System.Video.FrameHeight")?))
        }),
        Sort::Length => property("System.Media.Duration"),
        Sort::Owner => security::read(path)
            .ok()
            .and_then(|s| s.owner)
            .map(|o| o.name),
        Sort::Size => Some(crate::props::folder_size(path).to_string()),
        _ => None,
    }
    .unwrap_or_default()
}

impl Facts {
    pub fn new() -> Self {
        Self {
            known: HashMap::new(),
            asked: HashSet::new(),
            unsorted: 0,
            worker: None,
        }
    }

    /// `msg` is posted to `win` when something was found out.
    pub fn start(&mut self, win: Win, msg: u32) {
        let (tx, rx) = channel();
        let worker = Worker::new("files-facts", move |(path, what): Key| {
            let fact = find(&path, what);
            if tx.send(((path, what), fact)).is_ok() {
                win.post(msg, 0, 0);
            }
        });
        self.worker = Some((worker, rx));
    }

    /// What is known, as it is sorted and shown.
    pub fn get(&self, path: &Path, what: Sort) -> Option<&str> {
        // A lookup without making a path of its own would need another map.
        let key = (path.to_path_buf(), what);
        self.known.get(&key).map(String::as_str)
    }

    /// Asks for it, once.
    pub fn want(&mut self, path: &Path, what: Sort) {
        let key = (path.to_path_buf(), what);
        if self.known.contains_key(&key) || !self.asked.insert(key.clone()) {
            return;
        }
        match &self.worker {
            Some((w, _)) => {
                w.push(key);
            }
            // A snapshot: at once.
            None => {
                let fact = find(path, what);
                self.known.insert(key, fact);
            }
        }
    }

    /// Takes in what was found out; whether there was something.
    pub fn take(&mut self) -> bool {
        let Some((_, rx)) = &self.worker else {
            return false;
        };
        let before = self.known.len();
        self.known.extend(rx.try_iter());
        self.unsorted += self.known.len() - before;
        self.known.len() != before
    }

    /// Whether to put the list in order again by what was found out: not for each of thousands
    /// of files, which takes longer than finding it out.
    pub fn worth_sorting(&mut self) -> bool {
        let all = self.known.len() >= self.asked.len();
        let sort = all || self.unsorted * 8 >= self.known.len();
        if sort {
            self.unsorted = 0;
        }
        sort
    }

    /// Other files are shown, or these changed.
    pub fn forget(&mut self) {
        self.known.clear();
        self.asked.clear();
        self.unsorted = 0;
    }
}
