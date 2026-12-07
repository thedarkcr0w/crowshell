//! Disk usage analysis (WinDirStat-style): a parallel folder scan, a compact size tree, and a
//! squarified treemap layout.
//!
//! The scan runs one worker per hardware thread, pulling folders from a shared stack. Each
//! folder is read in 256 KB batches (`files::DirReader`), so sizes and attributes come from the
//! listing itself with no call per file. Workers keep their results in local chunks (no shared
//! lock per entry) and add to the progress counters once per folder; the window reads those
//! when the scanner posts a notification (at most ten times a second).
//!
//! Folders that are reparse points (junctions, symbolic links, mount points) are not entered:
//! no loops and no counting a folder twice. Files that are reparse points (cloud placeholders,
//! deduplicated files) are counted with their logical size.
//!
//! The tree keeps names in one arena and children in one flat array (each node owns a range),
//! about 45 bytes per entry plus its name.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crow_render::Rect;
use crow_win32::Win;
use crow_win32::files::{ATTR_DIRECTORY, ATTR_REPARSE_POINT, DirReader};

const BACKSLASH: u16 = 0x5C;

#[derive(Clone, Copy, Debug, Default)]
pub struct Node {
    pub size: u64,
    /// Files below (1 for a file).
    pub files: u32,
    pub parent: u32,
    first: u32,
    count: u32,
    name_off: u32,
    name_len: u16,
    /// Index into [`Tree::exts`] for files.
    pub ext: u16,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub root: PathBuf,
    /// Node 0 is the root folder; folders come first, then files.
    pub nodes: Vec<Node>,
    /// Number of folders (nodes `0..dirs`).
    pub dirs: u32,
    names: String,
    /// Children of every node, each node's range sorted largest first.
    kids: Vec<u32>,
    /// Extensions by id ("" for none), and their total sizes, largest first in `top_exts`.
    pub exts: Vec<String>,
    pub top_exts: Vec<(u16, u64)>,
    /// Folders that could not be read (access denied or gone).
    pub denied: u64,
    pub elapsed: Duration,
}

impl Tree {
    pub fn name(&self, id: u32) -> &str {
        let n = &self.nodes[id as usize];
        &self.names[n.name_off as usize..n.name_off as usize + n.name_len as usize]
    }

    pub fn children(&self, id: u32) -> &[u32] {
        let n = &self.nodes[id as usize];
        &self.kids[n.first as usize..(n.first + n.count) as usize]
    }

    pub fn path_of(&self, mut id: u32) -> PathBuf {
        let mut parts = Vec::new();
        while id != 0 {
            parts.push(id);
            id = self.nodes[id as usize].parent;
        }
        let mut p = self.root.clone();
        for part in parts.into_iter().rev() {
            p.push(self.name(part));
        }
        p
    }

    /// Approximate heap use, for measurements.
    pub fn heap_bytes(&self) -> usize {
        self.nodes.capacity() * std::mem::size_of::<Node>()
            + self.kids.capacity() * 4
            + self.names.capacity()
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

/// What one worker found: folder and file records with names in a local arena.
#[derive(Default)]
struct Chunk {
    names: String,
    /// (id, parent, name offset, name length)
    dirs: Vec<(u32, u32, u32, u16)>,
    files: Vec<FileRec>,
    denied: u64,
}

struct FileRec {
    size: u64,
    parent: u32,
    name_off: u32,
    name_len: u16,
}

/// A folder to read: its full path (UTF-16, no NUL) and node id.
type Job = (Vec<u16>, u32);

struct Shared {
    /// Pending folders, and the number of workers reading one (who may add more).
    queue: Mutex<(Vec<Job>, usize)>,
    wake: Condvar,
    next_id: AtomicU32,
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

/// `\\?\` + the absolute path, so paths longer than MAX_PATH work.
fn long_path(root: &Path) -> Vec<u16> {
    let s = std::path::absolute(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\") {
        if rest.starts_with("?\\") {
            s.encode_utf16().collect()
        } else {
            // \\server\share -> \\?\UNC\server\share
            format!("\\\\?\\UNC\\{rest}").encode_utf16().collect()
        }
    } else {
        format!("\\\\?\\{s}").encode_utf16().collect()
    }
}

fn scan(root: &Path, progress: &Arc<Progress>, notify: Option<(&Win, u32)>) -> Option<Tree> {
    let started = Instant::now();
    let shared = Arc::new(Shared {
        queue: Mutex::new((vec![(long_path(root), 0)], 0)),
        wake: Condvar::new(),
        next_id: AtomicU32::new(1),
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
    while !handles.iter().all(|h| h.is_finished()) {
        std::thread::sleep(Duration::from_millis(if notify.is_some() {
            100
        } else {
            5
        }));
        if let Some((win, msg)) = notify {
            win.post(msg, 0, 0);
        }
    }
    let chunks: Vec<Chunk> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }
    let ndirs = shared.next_id.load(Ordering::Relaxed);
    Some(assemble(root, chunks, ndirs, started.elapsed()))
}

fn push_name(arena: &mut String, name: &[u16]) -> (u32, u16) {
    let off = arena.len();
    arena.extend(char::decode_utf16(name.iter().copied()).map(|c| c.unwrap_or('\u{FFFD}')));
    (
        off as u32,
        (arena.len() - off).min(u16::MAX as usize) as u16,
    )
}

fn worker(s: &Shared) -> Chunk {
    let mut out = Chunk::default();
    let mut reader = DirReader::new();
    let mut found: Vec<Job> = Vec::new();
    loop {
        let (mut path, id) = {
            let Ok(mut q) = s.queue.lock() else {
                return out;
            };
            loop {
                if s.progress.cancel.load(Ordering::Relaxed) {
                    q.0.clear();
                    s.wake.notify_all();
                    return out;
                }
                if let Some(j) = q.0.pop() {
                    q.1 += 1; // busy workers
                    break j;
                }
                if q.1 == 0 {
                    s.wake.notify_all();
                    return out; // nothing queued and nobody can add more
                }
                q = match s.wake.wait_timeout(q, Duration::from_millis(50)) {
                    Ok((g, _)) => g,
                    Err(_) => return out,
                };
            }
        };
        let (mut files, mut bytes) = (0u64, 0u64);
        let base = path.len();
        if path.last() != Some(&BACKSLASH) {
            path.push(BACKSLASH);
        }
        path.push(0);
        let r = reader.read(&path, |e| {
            if e.attributes & ATTR_DIRECTORY != 0 {
                if e.attributes & ATTR_REPARSE_POINT != 0 {
                    return; // junctions, symbolic links, mount points
                }
                let child = s.next_id.fetch_add(1, Ordering::Relaxed);
                let (off, len) = push_name(&mut out.names, e.name);
                out.dirs.push((child, id, off, len));
                let mut p = Vec::with_capacity(path.len() + e.name.len());
                p.extend_from_slice(&path[..path.len() - 1]);
                p.extend_from_slice(e.name);
                found.push((p, child));
            } else {
                let (off, len) = push_name(&mut out.names, e.name);
                out.files.push(FileRec {
                    size: e.size,
                    parent: id,
                    name_off: off,
                    name_len: len,
                });
                files += 1;
                bytes += e.size;
            }
        });
        if r.is_err() {
            out.denied += 1;
        }
        path.truncate(base);
        let p = &s.progress;
        p.files.fetch_add(files, Ordering::Relaxed);
        p.bytes.fetch_add(bytes, Ordering::Relaxed);
        p.dirs.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut q) = s.queue.lock() {
            q.0.append(&mut found);
            q.1 -= 1;
            s.wake.notify_all();
        }
    }
}

/// The extension of a file name, as `Path::extension` does it ("" for ".gitignore").
fn ext_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    }
}

/// Builds the tree: folders are nodes `0..ndirs` (by id), files follow. Sizes are summed
/// bottom-up; a child folder's id is always greater than its parent's, so walking ids
/// downwards finishes every folder before its parent.
fn assemble(root: &Path, chunks: Vec<Chunk>, ndirs: u32, elapsed: Duration) -> Tree {
    let nfiles: usize = chunks.iter().map(|c| c.files.len()).sum();
    let total = ndirs as usize + nfiles;
    let mut names = String::with_capacity(chunks.iter().map(|c| c.names.len()).sum());
    let mut nodes = vec![
        Node {
            is_dir: true,
            ..Node::default()
        };
        ndirs as usize
    ];
    nodes.reserve_exact(nfiles);
    let mut denied = 0;
    let mut exact: HashMap<String, u16> = HashMap::new();
    let mut canonical: HashMap<String, u16> = HashMap::new();
    let mut exts: Vec<String> = Vec::new();
    let mut ext_sizes: Vec<u64> = Vec::new();
    for c in chunks {
        let base = names.len() as u32;
        names.push_str(&c.names);
        denied += c.denied;
        for (id, parent, off, len) in c.dirs {
            let n = &mut nodes[id as usize];
            n.parent = parent;
            n.name_off = base + off;
            n.name_len = len;
        }
        for f in c.files {
            let name = &c.names[f.name_off as usize..f.name_off as usize + f.name_len as usize];
            let ext = ext_of(name);
            let e = match exact.get(ext) {
                Some(&e) => e,
                None => {
                    let lower = ext.to_lowercase();
                    let e = *canonical.entry(lower.clone()).or_insert_with(|| {
                        exts.push(lower);
                        ext_sizes.push(0);
                        (exts.len() - 1).min(u16::MAX as usize) as u16
                    });
                    exact.insert(ext.to_string(), e);
                    e
                }
            };
            ext_sizes[e as usize] += f.size;
            nodes.push(Node {
                size: f.size,
                files: 1,
                parent: f.parent,
                first: 0,
                count: 0,
                name_off: base + f.name_off,
                name_len: f.name_len,
                ext: e,
                is_dir: false,
            });
        }
    }
    // Child ranges (counting sort by parent).
    for id in 1..total {
        let p = nodes[id].parent as usize;
        nodes[p].count += 1;
    }
    let mut next = 0u32;
    for n in nodes.iter_mut() {
        n.first = next;
        next += n.count;
    }
    let mut fill: Vec<u32> = nodes.iter().map(|n| n.first).collect();
    let mut kids = vec![0u32; total.saturating_sub(1)];
    for (id, n) in nodes.iter().enumerate().skip(1) {
        let p = n.parent as usize;
        kids[fill[p] as usize] = id as u32;
        fill[p] += 1;
    }
    drop(fill);
    // Folder sizes: files were added to their own nodes; push totals up, deepest ids first.
    for id in (1..total).rev() {
        let (p, size, files) = (nodes[id].parent as usize, nodes[id].size, nodes[id].files);
        nodes[p].size += size;
        nodes[p].files += files;
    }
    for id in 0..ndirs as usize {
        let (a, b) = (
            nodes[id].first as usize,
            (nodes[id].first + nodes[id].count) as usize,
        );
        kids[a..b].sort_unstable_by_key(|&c| std::cmp::Reverse(nodes[c as usize].size));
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
        dirs: ndirs,
        names,
        kids,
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
    if !n.is_dir || n.count == 0 || r.w < min_side * 2.0 || r.h < min_side * 2.0 {
        out.push((node, r));
        return;
    }
    let items: Vec<(u32, f64)> = tree
        .children(node)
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
    fn scan_sums_sizes_and_sorts_largest_first() {
        let dir = std::env::temp_dir().join("crowshell-analyze-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a").join("b")).unwrap();
        std::fs::write(dir.join("one.BIN"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join(".hidden"), vec![0u8; 7]).unwrap();
        std::fs::write(dir.join("a").join("two.txt"), vec![0u8; 300]).unwrap();
        std::fs::write(dir.join("a").join("b").join("three.txt"), vec![0u8; 200]).unwrap();
        let t = scan_blocking(&dir).unwrap();
        assert_eq!(t.nodes[0].size, 1507);
        assert_eq!(t.nodes[0].files, 4);
        assert_eq!(t.dirs, 3);
        let kids = t.children(0);
        assert_eq!(t.name(kids[0]), "one.BIN", "largest first");
        assert_eq!(t.exts[t.nodes[kids[0] as usize].ext as usize], "bin");
        let a = *kids.iter().find(|&&c| t.name(c) == "a").unwrap();
        assert_eq!(t.nodes[a as usize].size, 500);
        assert!(t.path_of(a).ends_with("a"));
        let txt = t.exts.iter().position(|e| e == "txt").unwrap() as u16;
        assert_eq!(t.top_exts.iter().find(|(e, _)| *e == txt).unwrap().1, 500);
        let hidden = *kids.iter().find(|&&c| t.name(c) == ".hidden").unwrap();
        assert_eq!(t.exts[t.nodes[hidden as usize].ext as usize], "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_paths_get_the_prefix() {
        let p = String::from_utf16(&long_path(Path::new(r"C:\Users"))).unwrap();
        assert_eq!(p, r"\\?\C:\Users");
        let unc = String::from_utf16(&long_path(Path::new(r"\\server\share"))).unwrap();
        assert_eq!(unc, r"\\?\UNC\server\share");
    }
}
