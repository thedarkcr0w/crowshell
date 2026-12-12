//! What Windows' shell and apps put in the menu of files and folders (7-Zip, "Edit with ...",
//! scans, "Include in library"), shown in Files' own menu at once, as Windows 10 did: no
//! "More options" to click first. Left out is what Files has an entry of its own for, and
//! what only Explorer can do, also what Store apps add that only Explorer can open ("Edit with
//! Photos" where Photos is a UWP app; `crow_win32::storeapps::verbs_needing_explorer`). "Open
//! with" is a submenu of the programs that open the file.
//!
//! The shell takes a moment to answer (the first time 0.2 s, then 30 ms), so the menu waits
//! for it, but not long: what comes too late is behind "More options". On the desktop it is
//! asked in the desktop's helper process ([`crate::aside`]), and what is picked is run in one.
//! It runs what was shown: the menu is built anew for that, and an entry is found again by
//! what it was, not only its number (`shellmenu::Picked`).

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crow_render::{Pixels, Renderer};
use crow_ui::menu::{Entry, Picture};
use crow_win32::shellmenu::{self, Node, Picked};
use crow_win32::{Hwnd, Win, handlers};

use crate::aside::Aside;

/// Ids of the shell's entries start here, and those of the programs to open a file with.
pub const FIRST: usize = 1000;
pub const APPS: usize = 2000;
const MOST_APPS: usize = 30;

/// How long the menu waits for the shell.
const PATIENCE: Duration = Duration::from_millis(400);

/// Commands of the shell's that Files has entries of its own for, or that only Explorer runs.
const OURS: [&str; 22] = [
    "open",
    "opennew",
    "explore",
    "opennewwindow",
    "opennewprocess",
    "opennewtab",
    "find",
    "cut",
    "copy",
    "paste",
    "delete",
    "rename",
    "link",
    "properties",
    "copyaspath",
    "openas",
    "runas",
    "print",
    "pintohome",
    "pintohomefile",
    "pintostartscreen",
    "windows.modernshare",
];
/// The same, of submenus and commands without a name for programs.
const OURS_BY_NAME: [&str; 6] = [
    "Open with",
    "Send to",
    "Give access to",
    "Share",
    "Restore previous versions",
    "Open in Terminal",
];
/// Explorer's: they open its Properties, or its sharing.
const EXPLORERS: [&str; 1] = ["previousversions"];

/// What was read for some files.
pub struct Read {
    paths: Vec<PathBuf>,
    nodes: Vec<Node>,
    /// Programs that open the file: the label, its id as the command, a picture.
    apps: Vec<Node>,
    /// Read in the desktop's helper process: what is picked is run in one, too.
    aside: bool,
}

#[derive(Default)]
pub struct ItemMenu {
    rx: Option<Receiver<Read>>,
    /// What came too late, for "More options".
    late: Option<Read>,
    /// More options was picked before it came.
    wanted: bool,
    /// What the entries shown do.
    paths: Vec<PathBuf>,
    commands: Vec<Picked>,
    apps: Vec<Node>,
    aside: bool,
}

/// In this process; on the desktop only its helper does.
pub fn read(paths: &[PathBuf]) -> (Vec<Node>, Vec<Node>) {
    let _com = crow_win32::com::init_sta();
    let mut nodes = shellmenu::tree(paths)
        .inspect_err(|e| eprintln!("the shell's menu: {e}"))
        .unwrap_or_default();
    let mut gone: Vec<String> = Vec::new();
    for p in paths.iter().filter(|p| p.is_file()) {
        gone.extend(crow_win32::storeapps::verbs_needing_explorer(p));
    }
    leave_out(&mut nodes, &gone);
    let file = match paths {
        [one] if one.is_file() => Some(one),
        _ => None,
    };
    let assoc = file
        .map(|f| crate::openwith::assoc_of(f))
        .unwrap_or_default();
    let mut apps = Vec::new();
    if !assoc.is_empty() {
        let px = 32;
        for h in handlers::list(&assoc).into_iter().take(MOST_APPS) {
            // A Store app's icon is looked up by its app's id.
            let image = crow_win32::files::icon(&h.icon_path(), px);
            apps.push(Node {
                label: h.name,
                command: Some(h.id),
                image,
                ..Default::default()
            });
        }
    }
    (nodes, apps)
}

impl ItemMenu {
    /// Reads what the shell has for `paths`, waiting a moment for it. `msg` is posted to `win`
    /// when it comes later.
    pub fn read(&mut self, win: Win, msg: u32, paths: Vec<PathBuf>, desktop: bool) -> Option<Read> {
        let (tx, rx) = channel();
        (self.late, self.wanted) = (None, false);
        let spawned = std::thread::Builder::new()
            .name("files-item-menu".into())
            .spawn(move || {
                let (nodes, apps) = match desktop {
                    true => Aside::default().items(&paths, read),
                    false => read(&paths),
                };
                let aside = desktop;
                if tx
                    .send(Read {
                        paths,
                        nodes,
                        apps,
                        aside,
                    })
                    .is_ok()
                {
                    win.post(msg, 0, 0);
                }
            });
        if spawned.is_err() {
            return None;
        }
        match rx.recv_timeout(PATIENCE) {
            Ok(r) => Some(r),
            Err(_) => {
                self.rx = Some(rx);
                None
            }
        }
    }

    /// What came late is here: true when it is to be shown now (More options was picked).
    pub fn arrived(&mut self) -> bool {
        if let Some(r) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.rx = None;
            self.late = Some(r);
        }
        self.late.is_some() && std::mem::take(&mut self.wanted)
    }

    /// More options was picked: the entries that came late, or `None` until they come.
    pub fn late(&mut self, r: &Renderer, choose: usize) -> Option<Vec<Entry>> {
        let Some(read) = self.late.take() else {
            self.wanted = self.rx.is_some();
            return None;
        };
        let mut out = Vec::new();
        self.add(r, read, &mut out);
        if let Some(Entry::Separator) = out.first() {
            out.remove(0);
        }
        if let Some(apps) = self.open_with(r, choose) {
            out.insert(0, apps);
        }
        Some(out)
    }

    /// Takes in what was read: its entries go into `out`, after a line; the programs are kept
    /// for [`Self::open_with`].
    pub fn add(&mut self, r: &Renderer, read: Read, out: &mut Vec<Entry>) {
        self.paths = read.paths;
        self.aside = read.aside;
        self.commands.clear();
        let mut kept: Vec<Entry> = Vec::new();
        for n in &read.nodes {
            if !ours(n) {
                kept.extend(self.entry(r, n, &[]));
            }
        }
        tidy(&mut kept);
        if !kept.is_empty() {
            out.push(Entry::Separator);
            out.extend(kept);
        }
        self.apps = read.apps;
    }

    /// "Open with": the programs that open the file, and `choose` for another one. `None`
    /// when none was read.
    pub fn open_with(&self, r: &Renderer, choose: usize) -> Option<Entry> {
        if self.apps.is_empty() {
            return None;
        }
        let mut entries: Vec<Entry> = (self.apps.iter().enumerate())
            .map(|(i, a)| Entry::Rich {
                id: APPS + i,
                glyph: ' ',
                picture: picture(r, a),
                label: a.label.clone(),
                checked: false,
                enabled: true,
            })
            .collect();
        entries.push(Entry::Separator);
        entries.push(Entry::Item {
            id: choose,
            glyph: '\u{E7AC}',
            label: "Choose another app…".into(),
            danger: false,
        });
        Some(Entry::Sub {
            glyph: '\u{E7AC}',
            picture: None,
            label: "Open with".into(),
            entries,
        })
    }

    /// One of the shell's entries, in the submenus called `above`.
    fn entry(&mut self, r: &Renderer, n: &Node, above: &[String]) -> Option<Entry> {
        if n.separator {
            return Some(Entry::Separator);
        }
        let mut labels = above.to_vec();
        labels.push(n.label.clone());
        if !n.sub.is_empty() {
            let entries = n.sub.iter().filter_map(|x| self.entry(r, x, &labels));
            let mut entries: Vec<Entry> = entries.collect();
            tidy(&mut entries);
            return (!entries.is_empty()).then(|| Entry::Sub {
                glyph: ' ',
                picture: picture(r, n),
                label: n.label.clone(),
                entries,
            });
        }
        if n.id == 0 {
            return None; // registry submenus' lines are for the desktop's menu
        }
        self.commands.push(Picked {
            id: n.id,
            labels,
            verb: n.verb.clone(),
        });
        Some(Entry::Rich {
            id: FIRST + self.commands.len() - 1,
            glyph: ' ',
            picture: picture(r, n),
            label: n.label.clone(),
            checked: n.checked,
            enabled: !n.disabled,
        })
    }

    /// Runs what was picked on a worker (it may show windows of its own). False when `id` is
    /// not one of these. `done` is told when it is done, and what went wrong.
    pub fn run(
        &self,
        owner: Hwnd,
        id: usize,
        done: impl FnOnce(Option<String>) + Send + 'static,
    ) -> bool {
        let paths = self.paths.clone();
        let job: Box<dyn FnOnce() -> Result<(), String> + Send> = if id >= APPS {
            let (Some(app), Some(file)) = (self.apps.get(id - APPS), paths.first()) else {
                return false;
            };
            let (app, file) = (app.command.clone().unwrap_or_default(), file.clone());
            let name = self.apps[id - APPS].label.clone();
            Box::new(move || {
                crate::openwith::open(&file, &app)
                    .map_err(|e| format!("{name} didn't open it: {}", e.message().trim_end()))
            })
        } else if id >= FIRST {
            let Some(picked) = self.commands.get(id - FIRST).cloned() else {
                return false;
            };
            let aside = self.aside;
            Box::new(move || {
                let here = || {
                    let done = shellmenu::invoke_tree(Some(owner), &paths, &picked);
                    done.map_err(|e| e.message().trim_end().to_string())
                };
                // The desktop keeps what it loads for good: there it is run elsewhere.
                let done = match aside {
                    true => Aside::default().invoke(&paths, &picked, owner, here),
                    false => here(),
                };
                done.map_err(|e| format!("That didn't work: {e}"))
            })
        } else {
            return false;
        };
        let spawned = std::thread::Builder::new()
            .name("files-item-command".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                done(job().err());
            });
        if let Err(e) = spawned {
            eprintln!("not run: {e}");
        }
        true
    }
}

/// Whether Files has this already, or only Explorer can do it.
fn ours(n: &Node) -> bool {
    let verb = n.verb.to_ascii_lowercase();
    if OURS.contains(&verb.as_str()) || EXPLORERS.contains(&verb.as_str()) {
        return true;
    }
    let label = n.label.trim_end_matches(['.', '…']);
    OURS_BY_NAME.iter().any(|o| o.eq_ignore_ascii_case(label))
}

/// Leaves out the entries with these verbs, also in submenus. (Pure; unit tested.)
fn leave_out(nodes: &mut Vec<Node>, verbs: &[String]) {
    if verbs.is_empty() {
        return;
    }
    nodes.retain(|n| n.verb.is_empty() || !verbs.iter().any(|v| v.eq_ignore_ascii_case(&n.verb)));
    for n in nodes {
        leave_out(&mut n.sub, verbs);
    }
}

/// No line at the start or end, nor two in a row.
fn tidy(v: &mut Vec<Entry>) {
    let mut out: Vec<Entry> = Vec::with_capacity(v.len());
    for e in v.drain(..) {
        let line = matches!(e, Entry::Separator);
        if line && out.last().is_none_or(|l| matches!(l, Entry::Separator)) {
            continue;
        }
        out.push(e);
    }
    while matches!(out.last(), Some(Entry::Separator)) {
        out.pop();
    }
    *v = out;
}

fn picture(r: &Renderer, n: &Node) -> Option<Picture> {
    let b = n.image.as_ref()?;
    let p = Pixels {
        width: b.width,
        height: b.height,
        data: b.data.clone(),
    };
    let img = r.image_from_pixels(&p, 96.0).ok()?;
    Some(Picture(Rc::new(img)))
}

/// `--snapshot-item-menu out.png <file>...`: "Open with" and what Windows and apps add for
/// them, with a submenu open (`CROWSHELL_SNAPSHOT_OPEN`, else "Open with").
pub fn snapshot(path: &str, files: &[String]) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let (nodes, apps) = read(&paths);
    let mut m = ItemMenu::default();
    let mut entries = Vec::new();
    let aside = false;
    m.add(
        &r,
        Read {
            paths,
            nodes,
            apps,
            aside,
        },
        &mut entries,
    );
    if let Some(apps) = m.open_with(&r, 0) {
        entries.insert(0, apps);
    }
    tidy(&mut entries);
    let wanted = std::env::var("CROWSHELL_SNAPSHOT_OPEN").unwrap_or("Open with".into());
    let open = entries
        .iter()
        .position(|e| matches!(e, Entry::Sub { label, .. } if *label == wanted));
    crow_ui::menu::snapshot_of(path, entries, open)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(label: &str, verb: &str) -> Node {
        Node {
            id: 7,
            label: label.into(),
            verb: verb.into(),
            ..Default::default()
        }
    }

    #[test]
    fn what_files_has_is_left_out() {
        assert!(ours(&node("Cut", "cut")));
        assert!(ours(&node("Open with...", "openas")));
        assert!(ours(&node("Restore previous versions", "PreviousVersions")));
        assert!(ours(&node("Send to", "")));
        assert!(ours(&node("Open with", "")));
        assert!(ours(&node(
            "Open in Terminal",
            "{9F156763-7844-4DC4-B2B1-901F640F5155}"
        )));
        assert!(!ours(&node("7-Zip", "")));
        assert!(!ours(&node(
            "Edit with IntelliJ IDEA",
            "Open with IntelliJ IDEA"
        )));
        assert!(!ours(&node("Edit", "edit")));
    }

    #[test]
    fn what_only_explorer_opens_is_left_out() {
        let mut sub = node("Clipchamp", "");
        sub.sub = vec![
            node("Edit with Clipchamp", "ClipchampEdit"),
            node("7z", "SevenZip"),
        ];
        let mut v = vec![node("Edit with Photos", "Edit"), node("Edit", "edit2"), sub];
        leave_out(&mut v, &["edit".into(), "clipchampedit".into()]);
        let labels: Vec<&str> = v.iter().map(|n| &*n.label).collect();
        assert_eq!(labels, ["Edit", "Clipchamp"]);
        assert_eq!(v[1].sub.len(), 1);
        let mut same = vec![node("A", "")];
        leave_out(&mut same, &["".into()]);
        assert_eq!(same.len(), 1);
    }

    #[test]
    fn lines_are_where_they_part_something() {
        let line = || Entry::Separator;
        let one = |id| Entry::Item {
            id,
            glyph: ' ',
            label: String::new(),
            danger: false,
        };
        let mut v = vec![line(), one(1), line(), line(), one(2), line()];
        tidy(&mut v);
        let shape: Vec<bool> = v.iter().map(|e| matches!(e, Entry::Separator)).collect();
        assert_eq!(shape, [false, true, false]);
    }
}
