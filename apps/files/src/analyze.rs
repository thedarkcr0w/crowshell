//! Disk usage analysis (WinDirStat-style): a parallel folder scan, a size tree, and a squarified
//! treemap layout.
//!
//! The scan runs on one worker per hardware thread pulling folders from a shared queue.
//! `std::fs::read_dir` on Windows returns each entry's size and attributes from the directory
//! listing itself, so there is no extra call per file. Junctions and symbolic links are not
//! followed (no loops, no counting a folder twice). Progress counters are atomics the window
//! reads when the scanner posts a notification (at most ten times a second).

use std::collections::{HashMap, VecDeque};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crow_render::Rect;
use crow_win32::Win;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub size: u64,
    /// Files below (1 for a file).
    pub files: u64,
    pub is_dir: bool,
    /// Index into [`Tree::exts`] for files.
    pub ext: u16,
    /// Children, largest first.
    pub children: Vec<u32>,
    pub parent: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub root: PathBuf,
    /// Node 0 is the root folder.
    pub nodes: Vec<Node>,
    /// Extensions by id ("" for none), and their total sizes, largest first in `top_exts`.
    pub exts: Vec<String>,
    pub top_exts: Vec<(u16, u64)>,
    /// Folders that could not be read (permissions).
    pub denied: u64,
    pub elapsed: Duration,
}

impl Tree {
    pub fn path_of(&self, mut id: u32) -> PathBuf {
        let mut parts = Vec::new();
        while id != 0 {
            parts.push(self.nodes[id as usize].name.clone());
            id = self.nodes[id as usize].parent;
        }
        let mut p = self.root.clone();
        for part in parts.into_iter().rev() {
            p.push(part);
        }
        p
    }
}

#[derive(Default)]
pub struct Progress {
    pub dirs: AtomicU64,
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub done: AtomicBool,
    pub cancel: AtomicBool,
}

/// A running or finished scan.
pub struct Scan {
    pub progress: Arc<Progress>,
    result: Arc<Mutex<Option<Tree>>>,
    pub started: Instant,
}

impl Scan {
    /// The finished tree, once (`None` while scanning).
    pub fn take(&self) -> Option<Tree> {
        self.result.lock().ok()?.take()
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

struct DirRec {
    id: u32,
    parent: u32,
    name: String,
    files: Vec<(String, u64, String)>,
}

/// A folder to read: path, id, parent id, name.
type Job = (PathBuf, u32, u32, String);

struct Shared {
    queue: Mutex<(VecDeque<Job>, usize)>,
    wake: Condvar,
    next_id: AtomicU32,
    records: Mutex<Vec<DirRec>>,
    denied: AtomicU64,
    progress: Arc<Progress>,
}

/// Starts scanning `root`; `msg` is posted to `win` for progress and once when finished.
pub fn start(root: PathBuf, win: Win, msg: u32) -> Scan {
    let progress = Arc::new(Progress::default());
    let result = Arc::new(Mutex::new(None));
    let started = Instant::now();
    let (p, r) = (progress.clone(), result.clone());
    let spawned = std::thread::Builder::new()
        .name("analyze".into())
        .spawn(move || {
            let tree = scan(&root, &p, Some((&win, msg)));
            if let (Some(t), Ok(mut slot)) = (tree, r.lock()) {
                *slot = Some(t);
            }
            p.done.store(true, Ordering::Release);
            win.post(msg, 0, 0);
        });
    if spawned.is_err() {
        progress.done.store(true, Ordering::Release);
    }
    Scan {
        progress,
        result,
        started,
    }
}

/// Scans `root` on the calling thread (snapshots and tests).
pub fn scan_blocking(root: &Path) -> Option<Tree> {
    scan(root, &Arc::new(Progress::default()), None)
}

fn scan(root: &Path, progress: &Arc<Progress>, notify: Option<(&Win, u32)>) -> Option<Tree> {
    let started = Instant::now();
    let shared = Arc::new(Shared {
        queue: Mutex::new((
            VecDeque::from([(root.to_path_buf(), 0, 0, String::new())]),
            0,
        )),
        wake: Condvar::new(),
        next_id: AtomicU32::new(1),
        records: Mutex::new(Vec::new()),
        denied: AtomicU64::new(0),
        progress: progress.clone(),
    });
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 16);
    let handles: Vec<_> = (0..workers)
        .map(|_| {
            let s = shared.clone();
            std::thread::spawn(move || worker(&s))
        })
        .collect();
    // Progress notifications while the workers run.
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let finished = handles.iter().all(|h| h.is_finished());
        if let Some((win, msg)) = notify {
            win.post(msg, 0, 0);
        }
        if finished {
            break;
        }
    }
    for h in handles {
        let _ = h.join();
    }
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let mut records = std::mem::take(&mut *shared.records.lock().ok()?);
    Some(assemble(
        root,
        &mut records,
        shared.denied.load(Ordering::Relaxed),
        started.elapsed(),
    ))
}

fn worker(s: &Shared) {
    loop {
        let job = {
            let Ok(mut q) = s.queue.lock() else { return };
            loop {
                if s.progress.cancel.load(Ordering::Relaxed) {
                    q.0.clear();
                    s.wake.notify_all();
                    return;
                }
                if let Some(j) = q.0.pop_front() {
                    q.1 += 1; // busy workers
                    break j;
                }
                if q.1 == 0 {
                    s.wake.notify_all();
                    return; // queue empty and nobody can add more
                }
                q = match s.wake.wait_timeout(q, Duration::from_millis(50)) {
                    Ok((g, _)) => g,
                    Err(_) => return,
                };
            }
        };
        let (dir, id, parent, dir_name) = job;
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        match std::fs::read_dir(&dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let Ok(meta) = e.metadata() else { continue };
                    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                        continue; // junctions, symlinks, cloud placeholders of folders
                    }
                    let name = e.file_name().to_string_lossy().into_owned();
                    if meta.is_dir() {
                        let child = s.next_id.fetch_add(1, Ordering::Relaxed);
                        subdirs.push((e.path(), child, name));
                    } else {
                        let size = meta.len();
                        s.progress.bytes.fetch_add(size, Ordering::Relaxed);
                        let ext = Path::new(&name)
                            .extension()
                            .map(|x| x.to_string_lossy().to_lowercase())
                            .unwrap_or_default();
                        files.push((name, size, ext));
                    }
                }
            }
            Err(_) => {
                s.denied.fetch_add(1, Ordering::Relaxed);
            }
        }
        s.progress
            .files
            .fetch_add(files.len() as u64, Ordering::Relaxed);
        s.progress.dirs.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut r) = s.records.lock() {
            r.push(DirRec {
                id,
                parent,
                name: dir_name,
                files,
            });
        }
        if let Ok(mut q) = s.queue.lock() {
            for (path, child, name) in subdirs {
                q.0.push_back((path, child, id, name));
            }
            q.1 -= 1;
            s.wake.notify_all();
        }
    }
}

/// Builds the node tree: folders first (node id = folder id), then files; sizes summed
/// bottom-up (a child folder's id is always greater than its parent's).
fn assemble(root: &Path, records: &mut [DirRec], denied: u64, elapsed: Duration) -> Tree {
    records.sort_by_key(|r| r.id);
    let ndirs = records.last().map_or(1, |r| r.id as usize + 1);
    let mut nodes: Vec<Node> = (0..ndirs)
        .map(|_| Node {
            name: String::new(),
            size: 0,
            files: 0,
            is_dir: true,
            ext: 0,
            children: Vec::new(),
            parent: 0,
        })
        .collect();
    let mut ext_ids: HashMap<String, u16> = HashMap::new();
    let mut exts: Vec<String> = Vec::new();
    let mut ext_sizes: Vec<u64> = Vec::new();
    for r in records.iter_mut() {
        let id = r.id as usize;
        nodes[id].name = std::mem::take(&mut r.name);
        nodes[id].parent = r.parent;
        if id != 0 {
            nodes[r.parent as usize].children.push(r.id);
        }
        for (name, size, ext) in r.files.drain(..) {
            let e = *ext_ids.entry(ext.clone()).or_insert_with(|| {
                exts.push(ext);
                ext_sizes.push(0);
                (exts.len() - 1).min(u16::MAX as usize) as u16
            });
            ext_sizes[e as usize] += size;
            let fid = nodes.len() as u32;
            nodes.push(Node {
                name,
                size,
                files: 1,
                is_dir: false,
                ext: e,
                children: Vec::new(),
                parent: r.id,
            });
            nodes[id].children.push(fid);
        }
    }
    // Folder sizes, deepest first.
    for id in (0..ndirs).rev() {
        let (size, files) = nodes[id]
            .children
            .iter()
            .map(|&c| (nodes[c as usize].size, nodes[c as usize].files))
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        nodes[id].size = size;
        nodes[id].files = files;
    }
    for id in 0..ndirs {
        let mut kids = std::mem::take(&mut nodes[id].children);
        kids.sort_by_key(|&c| std::cmp::Reverse(nodes[c as usize].size));
        nodes[id].children = kids;
    }
    let mut top_exts: Vec<(u16, u64)> = ext_sizes
        .iter()
        .enumerate()
        .map(|(i, s)| (i as u16, *s))
        .collect();
    top_exts.sort_by_key(|(_, s)| std::cmp::Reverse(*s));
    Tree {
        root: root.to_path_buf(),
        nodes,
        exts,
        top_exts,
        denied,
        elapsed,
    }
}

/// Squarified treemap (Bruls, Huizing, van Wijk): lays out `items` (id, weight), largest first,
/// in `r` with rectangles as close to square as possible.
pub fn squarify(items: &[(u32, f64)], r: Rect) -> Vec<(u32, Rect)> {
    let total: f64 = items.iter().map(|(_, w)| w.max(0.0)).sum();
    if total <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
        return Vec::new();
    }
    let scale = (r.w as f64 * r.h as f64) / total;
    let areas: Vec<(u32, f64)> = items
        .iter()
        .map(|(i, w)| (*i, w.max(0.0) * scale))
        .collect();
    let mut out = Vec::with_capacity(items.len());
    let mut rest = r;
    let mut i = 0;
    while i < areas.len() {
        let side = rest.w.min(rest.h) as f64;
        if side <= 0.0 {
            break;
        }
        // Grow the row while the worst aspect ratio improves.
        let mut j = i + 1;
        let worst = |row: &[(u32, f64)]| {
            let s: f64 = row.iter().map(|(_, a)| a).sum();
            let (mx, mn) = row.iter().fold((0.0f64, f64::MAX), |(mx, mn), (_, a)| {
                (mx.max(*a), mn.min(*a))
            });
            if s <= 0.0 || mn <= 0.0 {
                return f64::MAX;
            }
            ((side * side * mx) / (s * s)).max((s * s) / (side * side * mn))
        };
        while j < areas.len() && worst(&areas[i..=j]) <= worst(&areas[i..j]) {
            j += 1;
        }
        let row = &areas[i..j];
        let sum: f64 = row.iter().map(|(_, a)| a).sum();
        if rest.w >= rest.h {
            // Column on the left.
            let w = (sum / rest.h as f64) as f32;
            let mut y = rest.y;
            for (id, a) in row {
                let h = (*a / sum) as f32 * rest.h;
                out.push((*id, Rect::new(rest.x, y, w, h)));
                y += h;
            }
            rest = Rect::new(rest.x + w, rest.y, (rest.w - w).max(0.0), rest.h);
        } else {
            // Row on top.
            let h = (sum / rest.w as f64) as f32;
            let mut x = rest.x;
            for (id, a) in row {
                let w = (*a / sum) as f32 * rest.w;
                out.push((*id, Rect::new(x, rest.y, w, h)));
                x += w;
            }
            rest = Rect::new(rest.x, rest.y + h, rest.w, (rest.h - h).max(0.0));
        }
        i = j;
    }
    out
}

/// Leaf rectangles of the treemap of `node`: files, and folders too small to subdivide.
/// Folders are inset by a pixel so their outline shows.
pub fn layout(tree: &Tree, node: u32, r: Rect, min_side: f32, out: &mut Vec<(u32, Rect)>) {
    let n = &tree.nodes[node as usize];
    if !n.is_dir || n.children.is_empty() || r.w < min_side * 2.0 || r.h < min_side * 2.0 {
        out.push((node, r));
        return;
    }
    let items: Vec<(u32, f64)> = n
        .children
        .iter()
        .map(|&c| (c, tree.nodes[c as usize].size as f64))
        .filter(|(_, s)| *s > 0.0)
        .collect();
    for (id, cr) in squarify(&items, r) {
        if cr.w < 1.0 || cr.h < 1.0 {
            continue;
        }
        let child = &tree.nodes[id as usize];
        if child.is_dir && cr.w > 6.0 && cr.h > 6.0 {
            layout(tree, id, cr.inset(1.0, 1.0), min_side, out);
        } else {
            out.push((id, cr));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_the_rectangle_with_proportional_areas() {
        let items = vec![
            (0, 6.0),
            (1, 6.0),
            (2, 4.0),
            (3, 3.0),
            (4, 2.0),
            (5, 2.0),
            (6, 1.0),
        ];
        let r = Rect::new(0.0, 0.0, 600.0, 400.0);
        let out = squarify(&items, r);
        assert_eq!(out.len(), items.len());
        let total: f32 = out.iter().map(|(_, r)| r.w * r.h).sum();
        assert!((total - 240_000.0).abs() < 1.0, "{total}");
        for ((_, w), (_, rr)) in items.iter().zip(&out) {
            let expected = *w as f32 / 24.0 * 240_000.0;
            assert!((rr.w * rr.h - expected).abs() < 1.0);
            assert!(
                rr.x >= -0.01 && rr.right() <= 600.01 && rr.y >= -0.01 && rr.bottom() <= 400.01
            );
        }
    }

    #[test]
    fn scan_sums_sizes_and_skips_nothing() {
        let dir = std::env::temp_dir().join("crowshell-analyze-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a").join("b")).unwrap();
        std::fs::write(dir.join("one.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("a").join("two.txt"), vec![0u8; 300]).unwrap();
        std::fs::write(dir.join("a").join("b").join("three.txt"), vec![0u8; 200]).unwrap();
        let progress = Arc::new(Progress::default());
        let shared = Shared {
            queue: Mutex::new((VecDeque::from([(dir.clone(), 0, 0, String::new())]), 0)),
            wake: Condvar::new(),
            next_id: AtomicU32::new(1),
            records: Mutex::new(Vec::new()),
            denied: AtomicU64::new(0),
            progress: progress.clone(),
        };
        worker(&shared);
        let mut recs = shared.records.into_inner().unwrap();
        let t = assemble(&dir, &mut recs, 0, Duration::ZERO);
        assert_eq!(t.nodes[0].size, 1500);
        assert_eq!(t.nodes[0].files, 3);
        let first = &t.nodes[t.nodes[0].children[0] as usize];
        assert_eq!(first.name, "one.bin", "largest first");
        let a = t.nodes[0]
            .children
            .iter()
            .find(|&&c| t.nodes[c as usize].name == "a")
            .unwrap();
        assert_eq!(t.nodes[*a as usize].size, 500);
        assert!(t.path_of(*a).ends_with("a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
