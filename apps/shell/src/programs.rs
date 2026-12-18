//! What the classic start menu lists: the Start menu's folders as a tree, the programs pinned
//! to it, and those used most. The last two are kept in `%LOCALAPPDATA%\CrowShell`
//! (`start-pins.txt`, `start-usage.txt`); uses are only counted while the classic menu is
//! the one the user chose. What is started from the launcher is counted as well
//! (`launcher-usage.txt`), so that what is used is found first.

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
            .then_with(|| crate::quick::by_name(&a.name, &b.name))
    });
}

/// The Start menu's folders: everyone's and this user's, each the Start menu itself and its
/// Programs folder.
const ROOTS: [(Known, Known); 2] = [
    (Known::CommonStartMenu, Known::CommonPrograms),
    (Known::StartMenu, Known::Programs),
];

/// The Start menu: everyone's and this user's, as one. Reads the disk. What installers put
/// beside the Programs folder (Meta Horizon Link puts its folder there) is listed with what is
/// in it, as Windows' Start lists it.
pub fn tree() -> Vec<Node> {
    let mut all = Vec::new();
    for (menu, programs) in ROOTS {
        let programs = files::known_folder(programs).map(PathBuf::from);
        if let Some(dir) = &programs {
            merge(&mut all, read(dir, 0));
        }
        if let Some(menu) = files::known_folder(menu) {
            merge(&mut all, beside(Path::new(&menu), programs.as_deref()));
        }
    }
    tidy(&mut all);
    all
}

/// What is in the Start menu's folder `menu` but not in its Programs folder `programs`.
fn beside(menu: &Path, programs: Option<&Path>) -> Vec<Node> {
    let mut out = read(menu, 1);
    if let Some(name) = programs
        .filter(|p| p.parent().is_some_and(|up| same_path(up, menu)))
        .and_then(Path::file_name)
    {
        let name = name.to_string_lossy();
        out.retain(|n| !(n.is_folder() && n.name.eq_ignore_ascii_case(&name)));
    }
    out
}

/// Whether two paths are the same folder, as Windows compares names. (Pure.)
fn same_path(a: &Path, b: &Path) -> bool {
    let tidy = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    tidy(a) == tidy(b)
}

/// Something that is another when a program was installed or removed: the Start menu's folders
/// and when something in them came or went.
pub fn stamp() -> u64 {
    use std::hash::{Hash, Hasher};
    fn look(dir: &Path, depth: usize, h: &mut impl Hasher) {
        dir.hash(h);
        if let Ok(m) = std::fs::metadata(dir) {
            m.modified().ok().hash(h);
        }
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if depth < 7 && e.file_type().is_ok_and(|t| t.is_dir()) {
                look(&e.path(), depth + 1, h);
            }
        }
    }
    let mut h = std::hash::DefaultHasher::new();
    // The Start menu's folders hold their Programs folders, and what is beside them.
    for (menu, _) in ROOTS {
        if let Some(dir) = files::known_folder(menu) {
            look(Path::new(&dir), 0, &mut h);
        }
    }
    h.finish()
}

/// What a link that isn't to a website leads to ("steam://rungameid/..."). (Pure.)
fn link_of(text: &str) -> Option<&str> {
    let url = text.lines().find_map(|l| l.trim().strip_prefix("URL="))?;
    let web = url.starts_with("http:") || url.starts_with("https:") || url.starts_with("file:");
    (url.contains("://") && !web).then_some(url)
}

/// The programs in the Start menu's folders that are none of Windows' own: their names, and
/// what starts them. Reads shortcuts: needs COM.
pub fn startable() -> Vec<(String, String)> {
    let starts = |p: &Path| {
        let is = |x: &str| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(x));
        if is("url") {
            let text = std::fs::read(p).ok()?;
            return link_of(&String::from_utf8_lossy(&text)).map(str::to_string);
        }
        if !is("lnk") || windows_own(p) {
            return None;
        }
        let program = files::link_target(p).is_none_or(|to| {
            to.extension().is_some_and(|e| {
                let e = e.to_string_lossy().to_lowercase();
                ["exe", "bat", "cmd", "msc"].contains(&e.as_str())
            })
        });
        program.then(|| p.to_string_lossy().into_owned())
    };
    // What starts at sign-in isn't listed, as Windows doesn't.
    let startup: Vec<PathBuf> = [Known::Startup, Known::CommonStartup]
        .into_iter()
        .filter_map(|k| files::known_folder(k).map(PathBuf::from))
        .collect();
    flat(&tree())
        .into_iter()
        .filter(|(_, p)| !startup.iter().any(|s| p.starts_with(s)))
        .filter_map(|(name, p)| {
            let target = starts(&p)?;
            // By the name Windows shows, which may be another than the file's: the same
            // program would be there twice.
            Some((
                files::display_name(&p.to_string_lossy()).unwrap_or(name),
                target,
            ))
        })
        .collect()
}

/// Whether a shortcut or program is one of Windows' own that CrowShell has its own of. Reads
/// the shortcut: needs COM.
pub fn windows_own(p: &Path) -> bool {
    use crow_win32::instead;
    let path = p.to_string_lossy();
    if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
        return instead::stands_for_file(&path);
    }
    match files::link_target(p) {
        Some(to) => instead::stands_for_file(&to.to_string_lossy()),
        // Some lead to no file, but to a part of the shell.
        None => {
            let name = p.file_stem().map(|s| s.to_string_lossy().to_lowercase());
            let shells = [
                "administrative tools",
                "control panel",
                "file explorer",
                "run",
                "windows tools",
            ];
            path.to_lowercase().contains("\\start menu\\")
                && name.is_some_and(|n| shells.contains(&n.as_str()))
        }
    }
}

/// A tree without Windows' own programs.
pub fn without_windows(tree: Vec<Node>) -> Vec<Node> {
    fn pick(tree: &mut Vec<Node>) {
        tree.retain_mut(|n| {
            pick(&mut n.children);
            !n.path.as_deref().is_some_and(windows_own)
        });
    }
    let mut tree = tree;
    pick(&mut tree);
    tidy(&mut tree);
    tree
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

/// Seconds since 1970.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
        Self::read("start-usage.txt")
    }

    /// What was started from the launcher.
    pub fn of_launcher() -> Self {
        Self::read("launcher-usage.txt")
    }

    /// Something was started from the launcher.
    pub fn count_in_launcher(&mut self, what: &str) {
        self.bump(what, now());
        if let Some(f) = file("launcher-usage.txt")
            && let Err(e) = std::fs::write(&f, self.format())
        {
            eprintln!("launcher's uses not saved: {e}");
        }
    }

    /// How much better something fits what is typed for being used.
    pub fn bonus(&self, what: &str) -> u32 {
        self.0
            .get(what)
            .map_or(0, |(count, _)| (*count).min(10) * 25)
    }

    fn read(name: &str) -> Self {
        file(name)
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// A program was started.
    pub fn count(program: &str) {
        let mut u = Self::load();
        u.bump(program, now());
        if let Some(f) = file("start-usage.txt")
            && let Err(e) = std::fs::write(&f, u.format())
        {
            eprintln!("start menu's uses not saved: {e}");
        }
    }

    pub(crate) fn bump(&mut self, program: &str, now: u64) {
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

    #[test]
    fn what_is_beside_programs_is_listed_but_not_programs_again() {
        let menu = std::env::temp_dir().join(format!("crow-start-menu-{}", std::process::id()));
        let programs = menu.join("Programs");
        let meta = menu.join("Meta Horizon Link");
        for d in [&programs, &meta] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [
            programs.join("Inside.lnk"),
            meta.join("Meta Horizon Link.lnk"),
            menu.join("At the top.lnk"),
            menu.join("desktop.ini"),
        ] {
            std::fs::write(f, b"").unwrap();
        }
        let mut found = beside(&menu, Some(&programs));
        tidy(&mut found);
        let names: Vec<(&str, bool)> = found
            .iter()
            .map(|n| (n.name.as_str(), n.is_folder()))
            .collect();
        assert_eq!(names, [("At the top", false), ("Meta Horizon Link", true)]);
        assert_eq!(found[1].children[0].name, "Meta Horizon Link");
        // Named otherwise, or elsewhere: nothing is left out.
        let elsewhere = std::env::temp_dir().join("Programs");
        assert_eq!(beside(&menu, Some(&elsewhere)).len(), 3);
        assert!(same_path(
            Path::new("C:\\ProgramData\\Start Menu\\"),
            Path::new("c:/programdata/start menu")
        ));
        std::fs::remove_dir_all(&menu).unwrap();
    }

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
    fn links_that_start_something() {
        let game = "[InternetShortcut]\r\nIconIndex=0\r\nURL=steam://rungameid/10\r\n";
        assert_eq!(link_of(game), Some("steam://rungameid/10"));
        assert_eq!(
            link_of("[InternetShortcut]\nURL=https://example.com/\n"),
            None
        );
        assert_eq!(link_of("nothing"), None);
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
        assert!(u.bonus("C:\\a.exe") > u.bonus("C:\\b.exe"));
        assert_eq!(u.bonus("C:\\never.exe"), 0);
    }
}
