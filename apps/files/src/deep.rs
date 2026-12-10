//! Searching a folder and all its subfolders for names, on a worker thread.
//!
//! The filter field matches the folder shown as you type; Enter starts this deeper search. The
//! worker walks the tree with the fast folder reader, sends matches in batches (posting the
//! window each time), and stops early when cancelled (a new search, Esc, leaving the folder).
//! Links and junctions are not followed; system folders that only hold Windows' own data are
//! skipped.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_win32::Win;
use crow_win32::files::{ATTR_DIRECTORY, ATTR_HIDDEN, ATTR_REPARSE_POINT, DirReader};

use crate::listing::Entry;

/// At most this many matches are listed.
pub const MAX_RESULTS: usize = 5000;
/// Matches are sent at least this often while the walk goes on.
const BATCH_EVERY: Duration = Duration::from_millis(120);

pub enum Msg {
    Found(Vec<Entry>),
    /// The walk ended: folders read, and whether it stopped at [`MAX_RESULTS`].
    Done {
        folders: u64,
        capped: bool,
    },
}

pub struct Search {
    pub root: PathBuf,
    pub query: String,
    pub rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    pub done: bool,
    pub capped: bool,
    pub folders: u64,
}

impl Search {
    /// A search already done (for `--snapshot`).
    pub fn finished(root: PathBuf, query: String, rx: Receiver<Msg>) -> Self {
        Self {
            root,
            query,
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            done: true,
            capped: false,
            folders: 0,
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The lowercase words of a query.
pub fn words(q: &str) -> Vec<String> {
    q.split_whitespace().map(str::to_lowercase).collect()
}

/// Whether `name` contains every word (case-insensitive; pure, unit tested).
pub fn matches(name: &str, words: &[String]) -> bool {
    if words.is_empty() {
        return false;
    }
    let lower = name.to_lowercase();
    words.iter().all(|w| lower.contains(w.as_str()))
}

fn skip(name: &str) -> bool {
    name.eq_ignore_ascii_case("$Recycle.Bin")
        || name.eq_ignore_ascii_case("System Volume Information")
        || name.eq_ignore_ascii_case("$WinREAgent")
}

/// Starts searching `root` for `query`; `msg` is posted to `win` with each batch.
pub fn start(win: Win, msg: u32, root: PathBuf, query: String, show_hidden: bool) -> Search {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let (r, q) = (root.clone(), query.clone());
    let _ = std::thread::Builder::new()
        .name("files-search".into())
        .spawn(move || {
            let notify = || {
                win.post(msg, 0, 0);
            };
            walk(&notify, &r, &q, show_hidden, &stop, &tx)
        });
    Search {
        root,
        query,
        rx,
        cancel,
        done: false,
        capped: false,
        folders: 0,
    }
}

/// The whole search at once (for `--snapshot`).
pub fn search_now(root: &std::path::Path, query: &str) -> Vec<Entry> {
    let (tx, rx) = channel();
    walk(&|| {}, root, query, false, &AtomicBool::new(false), &tx);
    drop(tx);
    rx.into_iter()
        .flat_map(|m| match m {
            Msg::Found(v) => v,
            Msg::Done { .. } => Vec::new(),
        })
        .collect()
}

fn walk(
    notify: &dyn Fn(),
    root: &std::path::Path,
    query: &str,
    show_hidden: bool,
    stop: &AtomicBool,
    tx: &Sender<Msg>,
) {
    let w = words(query);
    let mut reader = DirReader::new();
    let mut queue: std::collections::VecDeque<PathBuf> = [root.to_path_buf()].into();
    let mut batch: Vec<Entry> = Vec::new();
    let mut sent_at = Instant::now();
    let (mut found, mut folders) = (0usize, 0u64);
    let flush = |batch: &mut Vec<Entry>| {
        if !batch.is_empty() && tx.send(Msg::Found(std::mem::take(batch))).is_ok() {
            notify();
        }
    };
    while let Some(dir) = queue.pop_front() {
        if stop.load(Ordering::Relaxed) || found >= MAX_RESULTS {
            break;
        }
        folders += 1;
        // Also of a network place.
        let wide = crow_win32::wide(&crow_win32::fileinfo::long(&dir).to_string_lossy());
        let _ = reader.read(&wide, |e| {
            let name = String::from_utf16_lossy(e.name);
            let is_dir = e.attributes & ATTR_DIRECTORY != 0;
            let hidden = e.attributes & ATTR_HIDDEN != 0;
            if hidden && !show_hidden {
                return;
            }
            let path = dir.join(&name);
            if is_dir && e.attributes & ATTR_REPARSE_POINT == 0 && !skip(&name) {
                queue.push_back(path.clone());
            }
            if found < MAX_RESULTS && matches(&name, &w) {
                found += 1;
                batch.push(Entry {
                    name,
                    path,
                    is_dir,
                    size: (!is_dir).then_some(e.size),
                    modified: u64::try_from(e.modified).ok(),
                    attrs: e.attributes,
                    hidden,
                    ..Default::default()
                });
            }
        });
        if sent_at.elapsed() >= BATCH_EVERY {
            flush(&mut batch);
            sent_at = Instant::now();
        }
    }
    flush(&mut batch);
    if !stop.load(Ordering::Relaxed) {
        let _ = tx.send(Msg::Done {
            folders,
            capped: found >= MAX_RESULTS,
        });
        notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{matches, words};

    /// Also by way of the network (this PC's own share, where there is one).
    #[test]
    fn folders_are_searched() {
        let d = std::env::temp_dir().join(format!("crow-search-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a").join("b")).unwrap();
        std::fs::write(d.join("a").join("b").join("needle.txt"), "x").unwrap();
        let found = |root: &std::path::Path| super::search_now(root, "needle").len();
        assert_eq!(found(&d), 1);
        let text = d.canonicalize().unwrap().to_string_lossy().into_owned();
        let share = text
            .replacen(r"\\?\", r"\\localhost\", 1)
            .replacen(':', "$", 1);
        let share = std::path::Path::new(&share);
        if share.is_dir() {
            assert_eq!(found(share), 1);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_word_must_appear() {
        let w = words("Tax 2024");
        assert!(matches("2024 tax return.pdf", &w));
        assert!(!matches("tax return.pdf", &w));
        assert!(!matches("anything", &words("   ")));
        assert!(matches("Résumé.docx", &words("RÉS")));
    }
}
