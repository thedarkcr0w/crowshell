//! Windows 7's and XP's folder tree in the sidebar, a Folder option ("Folders as a tree", off):
//! the user's folders, the pins and the drives open with a chevron to show the folders in them,
//! and those open in turn. What is in a folder is read on a thread of its own (a share that is
//! gone keeps one waiting 20 s), hidden ones as "Hidden items" says, in the order of names.
//! With "Expand to open folder" the tree opens down to the folder shown, which is selected.
//! Once a place of the sidebar was clicked, the arrow keys go through the tree (Left and Right
//! close and open), until the list is clicked.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_win32::files::{ATTR_DIRECTORY, ATTR_HIDDEN, ATTR_SYSTEM, DirReader};
use crow_win32::{Win, fileinfo};

use crate::{App, Model, SideLine, TREE_READY, places};

/// Folders read while the window waits this long are shown at once: nothing flickers.
const PATIENCE: Duration = Duration::from_millis(80);
/// Of more folders than this in one, it is not looked whether they have folders in them.
const LOOK_MOST: usize = 400;
/// The keys moved to another place of the tree: it is opened when they rest this long.
pub const TIMER: usize = 83;
pub const REST_MS: u32 = 350;

/// One place in the tree: under which place of the sidebar (and its heading) it is. The same
/// folder may be under two (Documents, and on C:), open in one and closed in the other.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Node {
    pub section: &'static str,
    pub root: PathBuf,
    pub path: PathBuf,
}

impl Node {
    pub fn top(section: &'static str, path: &Path) -> Self {
        Self {
            section,
            root: path.to_path_buf(),
            path: path.to_path_buf(),
        }
    }

    fn under(&self, path: PathBuf) -> Self {
        Self {
            section: self.section,
            root: self.root.clone(),
            path,
        }
    }
}

/// A folder in a folder.
#[derive(Clone, PartialEq, Debug)]
pub struct Kid {
    pub name: String,
    pub path: PathBuf,
    /// Whether there are folders in it: `None` when it wasn't looked (far away, or too many).
    pub more: Option<bool>,
    pub hidden: bool,
}

/// What a folder of the tree has in it.
pub enum Kids {
    Read(Vec<Kid>),
    Failed,
}

/// How a line of the tree is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fold {
    /// Nothing to open.
    Leaf,
    Closed,
    Open,
}

/// A line of the sidebar while the tree is on.
pub struct Twig {
    pub node: Node,
    pub depth: u8,
    pub fold: Fold,
}

type Heard = (PathBuf, bool, std::io::Result<Vec<Kid>>);

pub struct Tree {
    pub open: HashSet<Node>,
    kids: HashMap<PathBuf, Kids>,
    /// To be read, and being read.
    wanted: Vec<PathBuf>,
    reading: HashSet<PathBuf>,
    tx: Sender<Heard>,
    rx: Receiver<Heard>,
    /// The folder the tree is to open down to, and the folder it last did.
    target: Option<PathBuf>,
    followed: Option<PathBuf>,
    /// The line of the folder shown, when the tree has just opened down to it.
    pub reveal: Option<Node>,
    /// The arrow keys go to the tree, and where it is.
    pub keys: bool,
    pub cursor: Option<Node>,
}

impl Default for Tree {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            open: HashSet::new(),
            kids: HashMap::new(),
            wanted: Vec::new(),
            reading: HashSet::new(),
            tx,
            rx,
            target: None,
            followed: None,
            reveal: None,
            keys: false,
            cursor: None,
        }
    }
}

impl Tree {
    pub fn kids(&self, p: &Path) -> Option<&Kids> {
        self.kids.get(p)
    }

    /// What is in `p` is to be read (again).
    pub fn want(&mut self, p: &Path) {
        if !self.reading.contains(p) && !self.wanted.iter().any(|w| w == p) {
            self.wanted.push(p.to_path_buf());
        }
    }

    pub fn is_reading(&self, p: &Path) -> bool {
        self.reading.contains(p) || self.wanted.iter().any(|w| w == p)
    }

    pub fn expand(&mut self, node: &Node) {
        self.open.insert(node.clone());
        // Read again each time: what was made since is there.
        self.want(&node.path);
    }

    pub fn collapse(&mut self, node: &Node) {
        self.open.remove(node);
    }

    /// Whether `node` opened (else it closed).
    pub fn toggle(&mut self, node: &Node) -> bool {
        let open = !self.open.contains(node);
        match open {
            true => self.expand(node),
            false => self.collapse(node),
        }
        open
    }

    /// Everything open is read again; of what is closed nothing is kept (Refresh, or hidden
    /// folders are shown now, or not).
    pub fn again(&mut self) {
        let open: HashSet<PathBuf> = self.open.iter().map(|n| n.path.clone()).collect();
        self.kids.retain(|p, _| open.contains(p));
        for p in open {
            self.want(&p);
        }
    }

    /// The folder `p` may have changed: what is known of it is read again.
    pub fn fresh(&mut self, p: &Path) {
        if self.kids.contains_key(p) {
            self.want(p);
        }
    }

    /// What was read, kept; what was read with hidden folders shown when they are not any
    /// more (or the other way) is read again. Those that could not be read, and the reason.
    pub fn hear(&mut self, hidden: bool) -> (bool, Vec<(PathBuf, String)>) {
        let (mut any, mut failed) = (false, Vec::new());
        while let Ok((p, with_hidden, read)) = self.rx.try_recv() {
            self.reading.remove(&p);
            if with_hidden != hidden {
                self.want(&p);
                continue;
            }
            any = true;
            let kids = match read {
                Ok(k) => Kids::Read(k),
                Err(e) => {
                    failed.push((p.clone(), e.to_string()));
                    Kids::Failed
                }
            };
            self.kids.insert(p, kids);
        }
        (any, failed)
    }

    /// The folder shown is another: the tree is to open down to it.
    pub fn follow(&mut self, cwd: &Path) {
        if self.followed.as_deref() != Some(cwd) {
            self.followed = Some(cwd.to_path_buf());
            self.target = Some(cwd.to_path_buf());
        }
    }

    /// The tree is to open down to the folder shown again (an option changed).
    pub fn unfollow(&mut self) {
        self.followed = None;
        self.target = None;
    }

    /// Opens the tree from `root` towards the target as far as what is in the folders is
    /// known, and asks for the next. Whether anything opened.
    pub fn go_on(&mut self, root: Option<Node>) -> bool {
        let Some(target) = self.target.clone() else {
            return false;
        };
        let Some(mut node) = root else {
            self.target = None;
            return false;
        };
        let mut opened = false;
        loop {
            if !self.open.contains(&node) {
                opened = true;
                self.open.insert(node.clone());
            }
            if !self.kids.contains_key(&node.path) {
                self.want(&node.path);
            }
            if same(&node.path, &target) {
                self.target = None;
                self.reveal = Some(node);
                return opened;
            }
            let next = match self.kids.get(&node.path) {
                Some(Kids::Read(kids)) => kids.iter().find(|k| within(&k.path, &target)),
                Some(Kids::Failed) => None,
                // Not read yet: it goes on when it is.
                None if self.is_reading(&node.path) => return opened,
                None => None,
            };
            match next {
                Some(k) => node = node.under(k.path.clone()),
                // Not in the tree (hidden, or gone): as far as it goes.
                None => {
                    self.target = None;
                    return opened;
                }
            }
        }
    }

    /// Folders to read now; they are being read from now on.
    fn take_wanted(&mut self) -> Vec<PathBuf> {
        let all = std::mem::take(&mut self.wanted);
        for p in &all {
            self.reading.insert(p.clone());
        }
        all
    }
}

/// The same folder, whatever the case of its letters.
pub fn same(a: &Path, b: &Path) -> bool {
    a.components().count() == b.components().count() && within(a, b)
}

/// Whether `p` is `dir` or in it, whatever the case of the letters.
pub fn within(dir: &Path, p: &Path) -> bool {
    let name = |c: Component<'_>| c.as_os_str().to_string_lossy().to_lowercase();
    let mut inner = p.components();
    for c in dir.components() {
        match inner.next() {
            Some(o) if name(o) == name(c) => {}
            _ => return false,
        }
    }
    true
}

/// The folders in `dir`, in the order of their names; each with whether it has folders in it,
/// where that is quick to know.
pub fn read(dir: &Path, hidden: bool) -> std::io::Result<Vec<Kid>> {
    let mut reader = DirReader::new();
    let wide = |p: &Path| crow_win32::wide(&fileinfo::long(p).to_string_lossy());
    let shown = |attrs: u32| hidden || attrs & (ATTR_HIDDEN | ATTR_SYSTEM) == 0;
    let mut found = Vec::new();
    reader
        .read(&wide(dir), |e| {
            if e.attributes & ATTR_DIRECTORY != 0 && shown(e.attributes) {
                let hidden = e.attributes & (ATTR_HIDDEN | ATTR_SYSTEM) != 0;
                found.push((String::from_utf16_lossy(e.name), hidden));
            }
        })
        .map_err(std::io::Error::from)?;
    let key = |s: &str| s.to_lowercase();
    found.sort_by(|a, b| crow_win32::files::natural(&key(&a.0), &key(&b.0)));
    // Far away each would take its time.
    let look = !places::is_far(dir);
    let kids = found.into_iter().enumerate().map(|(i, (name, hidden))| {
        let path = dir.join(&name);
        let more = (look && i < LOOK_MOST).then(|| {
            let mut any = false;
            let read = reader.read(&wide(&path), |e| {
                any |= e.attributes & ATTR_DIRECTORY != 0 && shown(e.attributes);
            });
            // One that can't be read has nothing to show.
            any && read.is_ok()
        });
        Kid {
            name,
            path,
            more,
            hidden,
        }
    });
    Ok(kids.collect())
}

impl Model {
    /// The tree's line for a place of the sidebar, or a folder in it.
    pub(crate) fn twig(&self, node: Node, depth: u8, more: Option<bool>) -> Twig {
        let open = self.tree.open.contains(&node);
        let fold = match self.tree.kids(&node.path) {
            Some(Kids::Read(k)) if k.is_empty() => Fold::Leaf,
            Some(Kids::Failed) => Fold::Leaf,
            None if more == Some(false) => Fold::Leaf,
            _ if open => Fold::Open,
            _ => Fold::Closed,
        };
        Twig { node, depth, fold }
    }

    /// The folders in an open line of the tree, and theirs, after it.
    pub(crate) fn grow(&self, lines: &mut Vec<SideLine>, node: &Node, depth: u8) {
        // A folder that is in itself (a link) is not opened for ever.
        if depth > 60 || !self.tree.open.contains(node) {
            return;
        }
        let Some(Kids::Read(kids)) = self.tree.kids(&node.path) else {
            return;
        };
        for k in kids {
            let child = node.under(k.path.clone());
            lines.push(SideLine::Place(crate::Place {
                glyph: '\u{E8B7}',
                label: k.name.clone(),
                path: k.path.clone(),
                space: None,
                twig: Some(self.twig(child.clone(), depth, k.more)),
                hidden: k.hidden,
            }));
            self.grow(lines, &child, depth + 1);
        }
    }

    /// The line of the sidebar that is this place of the tree.
    pub(crate) fn line_of(&self, node: &Node) -> Option<usize> {
        self.sidebar.iter().position(|l| match l {
            SideLine::Place(p) => p.twig.as_ref().is_some_and(|t| t.node == *node),
            SideLine::Header(_) => false,
        })
    }

    pub(crate) fn twig_at(&self, i: usize) -> Option<&Twig> {
        match self.sidebar.get(i)? {
            SideLine::Place(p) => p.twig.as_ref(),
            SideLine::Header(_) => None,
        }
    }

    /// The line of the folder shown: where the keys are, else under the place nearest to it.
    pub(crate) fn shown_line(&self) -> Option<usize> {
        let here = self
            .sidebar
            .iter()
            .enumerate()
            .filter_map(|(i, l)| match l {
                SideLine::Place(p) if p.path == self.cwd => Some((i, p.twig.as_ref()?)),
                _ => None,
            });
        let here: Vec<(usize, &Twig)> = here.collect();
        let keys = here
            .iter()
            .find(|(_, t)| self.tree.cursor.as_ref() == Some(&t.node));
        let near = || {
            let by_root = |(_, t): &&(usize, &Twig)| t.node.root.components().count();
            here.iter().rev().max_by_key(by_root)
        };
        keys.or_else(near).map(|(i, _)| *i)
    }

    /// The sidebar again, as far as it was scrolled.
    pub(crate) fn residebar(&mut self) {
        let scroll = self.side_scroll;
        self.build_sidebar();
        self.side_scroll = scroll;
        self.hover = None;
    }

    /// Of the places in the sidebar that can be opened, the one the folder shown is in that is
    /// nearest to it (Documents rather than C:).
    fn root_of(&self, p: &Path) -> Option<Node> {
        let tops = self.sidebar.iter().filter_map(|l| match l {
            SideLine::Place(p) => p.twig.as_ref().filter(|t| t.depth == 0),
            SideLine::Header(_) => None,
        });
        let tops = tops.filter(|t| within(&t.node.path, p));
        // The first of those as near: Places before Pinned.
        tops.rev()
            .max_by_key(|t| t.node.path.components().count())
            .map(|t| t.node.clone())
    }

    /// The tree opens down to the folder shown, as far as it is known; whether it changed.
    pub(crate) fn follow_tree(&mut self) -> bool {
        if !self.options.tree || self.desktop {
            return false;
        }
        if self.options.expand_open {
            let cwd = self.cwd.clone();
            self.tree.follow(&cwd);
        }
        // Under the line one clicked, rather than elsewhere.
        let target = self.tree.target.as_ref();
        let cursor =
            self.tree.cursor.as_ref().filter(|c| {
                target.is_some_and(|t| within(&c.path, t)) && self.line_of(c).is_some()
            });
        let root = cursor
            .cloned()
            .or_else(|| target.and_then(|t| self.root_of(t)));
        let opened = self.tree.go_on(root);
        if opened {
            self.residebar();
        }
        opened
    }

    /// For snapshots: the tree as it would be, read here and now.
    pub(crate) fn tree_now(&mut self) {
        self.build_sidebar();
        for _ in 0..64 {
            self.follow_tree();
            let wanted = self.tree.take_wanted();
            if wanted.is_empty() {
                break;
            }
            for p in wanted {
                let r = read(&p, self.show_hidden);
                let _ = self.tree.tx.send((p, self.show_hidden, r));
            }
            self.hear_tree();
        }
    }

    /// What was read came: the sidebar shows it.
    pub(crate) fn hear_tree(&mut self) -> bool {
        let (any, failed) = self.tree.hear(self.show_hidden);
        if !any {
            return false;
        }
        // Only of what one asked to open.
        let open = |p: &PathBuf| self.tree.open.iter().any(|n| n.path == *p);
        if let Some((p, why)) = failed.iter().find(|(p, _)| open(p)) {
            let name = crate::folder_label(p);
            self.note = Some((format!("Can't open {name}: {why}"), true));
        }
        self.follow_tree();
        self.residebar();
        true
    }

    /// The line `i` is opened or closed.
    pub(crate) fn toggle_twig(&mut self, i: usize) -> bool {
        let Some(t) = self.twig_at(i).filter(|t| t.fold != Fold::Leaf) else {
            return false;
        };
        let node = t.node.clone();
        self.tree.toggle(&node);
        self.residebar();
        true
    }

    /// Where the chevron of line `i` is, for clicks.
    pub(crate) fn chevron_at(&self, i: usize, x: f32) -> bool {
        let Some(t) = self.twig_at(i).filter(|t| t.fold != Fold::Leaf) else {
            return false;
        };
        let left = 10.0 + crate::indent(t.depth);
        (left - 4.0..left + CHEVRON_W + 2.0).contains(&x)
    }

    /// The sidebar is scrolled so that line `i` is seen.
    pub(crate) fn side_into_view(&mut self, size: (f32, f32), i: usize) {
        let area = self.side_area(size);
        let Some(r) = self.side_rows().get(i).copied() else {
            return;
        };
        let max = self.side_max_scroll(size);
        if r.y < area.y {
            self.side_scroll = (self.side_scroll - (area.y - r.y) - 4.0).clamp(0.0, max);
        } else if r.bottom() > area.bottom() {
            let by = r.bottom() - area.bottom() + 4.0;
            self.side_scroll = (self.side_scroll + by).clamp(0.0, max);
        }
    }
}

/// How wide the chevron is.
pub const CHEVRON_W: f32 = 14.0;

impl App {
    /// Folders the tree waits for are read, each on a thread of its own.
    pub(crate) fn read_tree(&mut self, win: Win) {
        let wanted = self.model.tree.take_wanted();
        if wanted.is_empty() {
            return;
        }
        let hidden = self.model.show_hidden;
        let mut started = 0;
        for dir in wanted {
            let tx = self.model.tree.tx.clone();
            let p = dir.clone();
            let spawned = std::thread::Builder::new()
                .name("files-tree".into())
                .spawn(move || {
                    let read = read(&p, hidden);
                    if tx.send((p, hidden, read)).is_ok() {
                        win.post(TREE_READY, 0, 0);
                    }
                });
            match spawned {
                Ok(_) => started += 1,
                Err(e) => {
                    let _ = self.model.tree.tx.send((dir, hidden, Err(e)));
                }
            }
        }
        // Mostly they are there at once.
        let until = Instant::now() + PATIENCE;
        let mut came = 0;
        while came < started {
            let left = until.saturating_duration_since(Instant::now());
            match self.model.tree.rx.recv_timeout(left) {
                Ok(heard) => {
                    came += 1;
                    // Back in line, for `hear`.
                    let _ = self.model.tree.tx.send(heard);
                }
                Err(_) => break,
            }
            if came < started && Instant::now() >= until {
                break;
            }
        }
        if came > 0 {
            self.tree_heard(win);
        }
    }

    /// What the tree waited for came.
    pub(crate) fn tree_heard(&mut self, win: Win) {
        if self.model.hear_tree() {
            self.reveal_in_tree(win);
            // What was found may be wanted further down.
            self.tree_changed(win);
        }
    }

    /// Lines of the tree came or went: what is asked for is read, and the sidebar isn't
    /// scrolled further than it goes.
    pub(crate) fn tree_changed(&mut self, win: Win) {
        let max = self.model.side_max_scroll(Self::size(win));
        self.model.side_scroll = self.model.side_scroll.min(max);
        self.read_tree(win);
        win.invalidate();
    }

    /// The folder shown changed: the tree follows.
    pub(crate) fn tree_follows(&mut self, win: Win) {
        if !self.model.options.tree {
            return;
        }
        if self.model.follow_tree() {
            win.invalidate();
        }
        self.reveal_in_tree(win);
        self.read_tree(win);
    }

    /// The line the tree opened down to is seen, and the keys are there.
    fn reveal_in_tree(&mut self, win: Win) {
        let Some(node) = self.model.tree.reveal.take() else {
            return;
        };
        if let Some(i) = self.model.line_of(&node) {
            self.model.tree.cursor = Some(node);
            self.model.side_into_view(Self::size(win), i);
            win.invalidate();
        }
    }

    /// A key, while the tree has them. Whether it was one of the tree's.
    pub(crate) fn tree_key(&mut self, win: Win, k: u16) -> bool {
        use crow_win32::msg::{self, *};
        let m = &self.model;
        if !m.options.tree
            || !m.tree.keys
            || m.rename.is_some()
            || m.path_edit.is_some()
            || m.searching
            || msg::key_down(VK_CONTROL)
            || msg::key_down(VK_MENU)
            || msg::key_down(VK_SHIFT)
        {
            return false;
        }
        let places: Vec<usize> = (0..m.sidebar.len())
            .filter(|&i| matches!(m.sidebar[i], SideLine::Place(_)))
            .collect();
        let at = m.tree.cursor.as_ref().and_then(|n| m.line_of(n));
        // Where the folder shown is, else the first.
        let at = at
            .or_else(|| {
                places
                    .iter()
                    .copied()
                    .find(|&i| m.place_path(i) == Some(&m.cwd))
            })
            .or(places.first().copied());
        let Some(at) = at else { return false };
        let k_at = places.iter().position(|&i| i == at).unwrap_or(0);
        let go = |to: usize| Some(places[to]);
        let mut open_now = false;
        let to = match k {
            _ if k == VK_UP.0 => go(k_at.saturating_sub(1)),
            _ if k == VK_DOWN.0 => go((k_at + 1).min(places.len() - 1)),
            _ if k == VK_HOME.0 => go(0),
            _ if k == VK_END.0 => go(places.len() - 1),
            _ if k == VK_RETURN.0 => {
                open_now = true;
                Some(at)
            }
            _ if k == VK_RIGHT.0 => match m.twig_at(at).map(|t| t.fold) {
                Some(Fold::Closed) => {
                    self.model.toggle_twig(at);
                    self.tree_changed(win);
                    return true;
                }
                // To the first folder in it.
                Some(Fold::Open) => match m.twig_at(at + 1) {
                    Some(t) if t.depth > m.twig_at(at).map_or(0, |t| t.depth) => Some(at + 1),
                    _ => Some(at),
                },
                _ => Some(at),
            },
            _ if k == VK_LEFT.0 => match m.twig_at(at) {
                Some(t) if t.fold == Fold::Open => {
                    self.model.toggle_twig(at);
                    self.tree_changed(win);
                    return true;
                }
                // To the folder it is in.
                Some(t) if t.depth > 0 => {
                    let depth = t.depth;
                    let up = (0..at)
                        .rev()
                        .find(|&i| m.twig_at(i).is_some_and(|t| t.depth < depth));
                    up.or(Some(at))
                }
                _ => Some(at),
            },
            // Back to the list.
            _ if k == VK_TAB.0 => {
                self.model.tree.keys = false;
                win.invalidate();
                return true;
            }
            _ => return false,
        };
        let Some(to) = to else { return false };
        let node = self.model.twig_at(to).map(|t| t.node.clone());
        self.model.tree.cursor = node;
        self.model.side_into_view(Self::size(win), to);
        win.kill_timer(TIMER);
        if open_now {
            self.open_cursor(win);
        } else if self.model.place_path(to) != Some(&self.model.cwd) {
            win.set_timer(TIMER, REST_MS);
        }
        win.invalidate();
        true
    }

    /// The place the keys went to is opened.
    pub(crate) fn open_cursor(&mut self, win: Win) {
        win.kill_timer(TIMER);
        let at = self
            .model
            .tree
            .cursor
            .as_ref()
            .and_then(|n| self.model.line_of(n));
        if let Some(i) = at {
            self.open_side(win, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_folder_whatever_the_case() {
        let p = Path::new;
        assert!(same(p(r"C:\Users\Me"), p(r"c:\users\me")));
        assert!(!same(p(r"C:\Users"), p(r"C:\Users\Me")));
        assert!(within(p(r"C:\Users"), p(r"c:\USERS\me\Ä")));
        assert!(within(p(r"C:\"), p(r"C:\x")));
        assert!(!within(p(r"C:\Users\Me"), p(r"C:\Users")));
        assert!(!within(p(r"C:\Use"), p(r"C:\Users")));
        assert!(!within(p("shell:Recent"), p(r"C:\Users")));
    }

    #[test]
    fn folders_in_the_order_of_their_names() {
        let dir = std::env::temp_dir().join(format!("crow-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["b", "A", "a10", "a9", "a9/in", "\u{1F600} smile"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("file.txt"), "x").unwrap();
        let kids = read(&dir, false).unwrap();
        let names: Vec<&str> = kids.iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, ["A", "a9", "a10", "b", "\u{1F600} smile"]);
        let more: Vec<Option<bool>> = kids.iter().map(|k| k.more).collect();
        assert_eq!(
            more,
            [
                Some(false),
                Some(true),
                Some(false),
                Some(false),
                Some(false)
            ]
        );
        assert!(read(&dir.join("gone"), false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_opens_down_to_a_folder_as_it_is_read() {
        let mut t = Tree::default();
        let root = Node::top("Places", Path::new(r"C:\Me"));
        t.follow(Path::new(r"c:\me\a\b"));
        // Nothing is known: C:\Me is opened and read.
        assert!(t.go_on(Some(root.clone())));
        assert!(t.open.contains(&root) && t.is_reading(Path::new(r"C:\Me")));
        let kid = |p: &str| Kid {
            name: p.rsplit('\\').next().unwrap().into(),
            path: p.into(),
            more: None,
            hidden: false,
        };
        let wanted = t.take_wanted();
        assert_eq!(wanted, [PathBuf::from(r"C:\Me")]);
        t.tx.send((wanted[0].clone(), false, Ok(vec![kid(r"C:\Me\A")])))
            .unwrap();
        // Read with hidden folders when they are not shown any more: again.
        t.tx.send((r"C:\Me\x".into(), true, Ok(Vec::new())))
            .unwrap();
        let (any, failed) = t.hear(false);
        assert!(any && failed.is_empty());
        assert!(t.is_reading(Path::new(r"C:\Me\x")) && t.kids(Path::new(r"C:\Me\x")).is_none());
        assert!(t.go_on(Some(root.clone())));
        let a = root.under(r"C:\Me\A".into());
        assert!(t.open.contains(&a) && t.reveal.is_none());
        // A is read: B is the folder, and is reached.
        t.tx.send((r"C:\Me\A".into(), false, Ok(vec![kid(r"C:\Me\A\B")])))
            .unwrap();
        t.hear(false);
        t.go_on(Some(root.clone()));
        let b = a.under(r"C:\Me\A\B".into());
        assert_eq!(t.reveal.as_ref(), Some(&b));
        assert!(t.open.contains(&b));
        // Nothing more to do until another folder is shown.
        assert!(!t.go_on(Some(root.clone())));
        t.follow(Path::new(r"c:\me\a\b"));
        assert!(!t.go_on(Some(root)));
    }
}
