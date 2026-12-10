//! What the classic start menu lists: the Start menu's folders as a tree, the programs pinned
//! to it, and those used most. The last two are kept in `%LOCALAPPDATA%\CrowShell`
//! (`start-pins.txt`, `start-usage.txt`); uses are only counted while the classic menu is
//! the one the user chose.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crow_win32::files::{self, Known};

use crate::pins::Pin;

/// A program, or a folder of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    /// The shortcut; `None` for a folder.
    pub path: Option<PathBuf>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn is_folder(&self) -> bool {
        self.path.is_none()
    }
}

/// The shortcuts under `dir`, folder by folder.
fn read(dir: &Path, depth: usize) -> Vec<Node> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.file_attributes() & HIDDEN != 0 {
            continue;
        }
        let path = e.path();
        if m.is_dir() {
            if depth < 6 {
                out.push(Node {
                    name: e.file_name().to_string_lossy().into_owned(),
                    path: None,
                    children: read(&path, depth + 1),
                });
            }
            continue;
        }
        let shortcut = path.extension().is_some_and(|x| {
            ["lnk", "url", "appref-ms", "exe"]
                .iter()
                .any(|s| x.eq_ignore_ascii_case(s))
        });
        if shortcut && let Some(stem) = path.file_stem() {
            out.push(Node {
                name: stem.to_string_lossy().into_owned(),
                path: Some(path.clone()),
                children: Vec::new(),
            });
        }
    }
    out
}

/// Puts `more` into `tree`: folders of the same name become one, a program that is in both
/// is there once.
fn merge(tree: &mut Vec<Node>, more: Vec<Node>) {
    for n in more {
        let same = tree
            .iter_mut()
            .find(|t| t.is_folder() == n.is_folder() && t.name.eq_ignore_ascii_case(&n.name));
        match same {
            Some(t) => merge(&mut t.children, n.children),
            None => tree.push(n),
        }
    }
}

/// Programs first, then folders, each by name; folders with nothing in them go.
fn tidy(tree: &mut Vec<Node>) {
    for n in tree.iter_mut() {
        tidy(&mut n.children);
    }
    tree.retain(|n| !n.is_folder() || !n.children.is_empty());
    tree.sort_by(|a, b| {
        a.is_folder()
            .cmp(&b.is_folder())
            .then_with(|| files::natural(&a.name, &b.name))
    });
}

/// The Start menu: everyone's and this user's, as one. Reads the disk.
pub fn tree() -> Vec<Node> {
    let mut all = Vec::new();
    for k in [Known::CommonPrograms, Known::Programs] {
        if let Some(dir) = files::known_folder(k) {
            merge(&mut all, read(Path::new(&dir), 0));
        }
    }
    tidy(&mut all);
    all
}

/// The programs in a tree, at any depth.
pub fn flat(tree: &[Node]) -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    for n in tree {
        if let Some(p) = &n.path {
            v.push((n.name.clone(), p.clone()));
        }
        v.extend(flat(&n.children));
    }
    v
}

fn file(name: &str) -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join(name),
    )
}

/// What is pinned to the start menu; CrowShell's own apps until the user pins something.
pub fn pins() -> Vec<Pin> {
    let saved = file("start-pins.txt").and_then(|f| std::fs::read_to_string(f).ok());
    if let Some(t) = saved {
        return crate::pins::parse(&t);
    }
    [
        ("crowshell-files.exe", "Files"),
        ("crowshell-terminal.exe", "Terminal"),
        ("crowshell-notepad.exe", "Notepad"),
        ("crowshell-calc.exe", "Calculator"),
        ("crowshell-photos.exe", "Photos"),
        ("crowshell-player.exe", "Player"),
        ("crowshell-tasks.exe", "Tasks"),
    ]
    .iter()
    .filter_map(|(exe, name)| {
        Some(Pin {
            path: crate::companion_path(exe)?,
            name: (*name).into(),
        })
    })
    .collect()
}

pub fn save_pins(pins: &[Pin]) {
    if let Some(f) = file("start-pins.txt")
        && let Err(e) = std::fs::write(&f, crate::pins::format(pins))
    {
        eprintln!("start menu's pins not saved: {e}");
    }
}

/// How often programs were started, and when last.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Usage(HashMap<String, (u32, u64)>);

impl Usage {
    /// At most this many are remembered.
    const MOST: usize = 200;

    /// `count<TAB>last<TAB>path` per line.
    fn parse(text: &str) -> Self {
        let line = |l: &str| {
            let mut f = l.splitn(3, '\t');
            let count = f.next()?.parse().ok()?;
            let last = f.next()?.parse().ok()?;
            Some((f.next()?.trim().to_string(), (count, last)))
        };
        Self(text.lines().filter_map(line).collect())
    }

    fn format(&self) -> String {
        self.top(Self::MOST)
            .iter()
            .filter_map(|p| Some(format!("{}\t{}\t{p}\n", self.0.get(p)?.0, self.0.get(p)?.1)))
            .collect()
    }

    pub fn load() -> Self {
        file("start-usage.txt")
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// A program was started.
    pub fn count(program: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut u = Self::load();
        u.bump(program, now);
        if let Some(f) = file("start-usage.txt")
            && let Err(e) = std::fs::write(&f, u.format())
        {
            eprintln!("start menu's uses not saved: {e}");
        }
    }

    fn bump(&mut self, program: &str, now: u64) {
        let key = self
            .0
            .keys()
            .find(|k| k.eq_ignore_ascii_case(program))
            .cloned()
            .unwrap_or_else(|| program.to_string());
        let e = self.0.entry(key).or_default();
        *e = (e.0.saturating_add(1), now);
    }

    /// The programs used most, the last used first among equals.
    pub fn top(&self, n: usize) -> Vec<String> {
        let mut v: Vec<(&String, &(u32, u64))> = self.0.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        v.into_iter().take(n).map(|(p, _)| p.clone()).collect()
    }

    pub fn forget(program: &str) {
        let mut u = Self::load();
        u.0.retain(|k, _| !k.eq_ignore_ascii_case(program));
        if let Some(f) = file("start-usage.txt") {
            let _ = std::fs::write(&f, u.format());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str) -> Node {
        Node {
            name: name.into(),
            path: Some(PathBuf::from(format!("C:\\{name}.lnk"))),
            children: Vec::new(),
        }
    }

    fn folder(name: &str, children: Vec<Node>) -> Node {
        Node {
            name: name.into(),
            path: None,
            children,
        }
    }

    #[test]
    fn two_start_menus_are_one() {
        let mut t = vec![
            folder("Games", vec![program("Chess")]),
            folder("Empty", vec![]),
            program("Zip"),
        ];
        merge(
            &mut t,
            vec![
                folder("games", vec![program("Ludo"), program("chess")]),
                program("Abacus"),
            ],
        );
        tidy(&mut t);
        let names: Vec<&str> = t.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Abacus", "Zip", "Games"]);
        assert_eq!(t[2].children.len(), 2);
        assert_eq!(flat(&t).len(), 4);
    }

    #[test]
    fn the_most_used_come_first() {
        let mut u = Usage::default();
        u.bump("C:\\a.exe", 1);
        u.bump("C:\\b.exe", 2);
        u.bump("c:\\A.EXE", 3);
        u.bump("C:\\c.exe", 4);
        assert_eq!(u.top(9), ["C:\\a.exe", "C:\\c.exe", "C:\\b.exe"]);
        assert_eq!(Usage::parse(&u.format()), u);
    }
}
