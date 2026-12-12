//! The menu of the desktop itself: CrowShell's entries where Explorer has its own (View, Sort
//! by, Refresh, Paste), and between them everything Windows and apps add to the desktop's
//! menu (graphics drivers' panels, "Open Git Bash here", submenus from the registry), read
//! from the shell (`crow_win32::shellmenu::background`).
//!
//! The shell's part takes a moment to read, so it is read ahead: when the desktop starts, and
//! again after each time the menu was opened. It is read, and what is picked of it run, in a
//! process of its own ([`crate::aside`]); the entry is found there again by what it was.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};

use crow_render::{Pixels, Renderer};
use crow_ui::menu::{Entry, Picture};
use crow_win32::shellmenu::{Node, Picked};
use crow_win32::{Hwnd, Win};

use crate::aside::Aside;

/// Ids of the shell's entries start here.
pub const FIRST: usize = 5000;

pub const LARGE: usize = 60;
pub const MEDIUM: usize = 61;
pub const SMALL: usize = 62;
pub const BY_NAME: usize = 63;
pub const BY_SIZE: usize = 64;
pub const BY_TYPE: usize = 65;
pub const BY_DATE: usize = 66;
pub const AUTO: usize = 67;
pub const ICONS: usize = 68;

/// Commands of the shell's that CrowShell has entries of its own for, or that only Explorer's
/// desktop can do.
const OURS: [&str; 11] = [
    "paste",
    "pastelink",
    "undo",
    "redo",
    "refresh",
    "Display",
    "Personalize",
    ".SpotlightLearnMore",
    ".SpotlightNextImage",
    "NextDesktopBackground",
    "{9F156763-7844-4DC4-B2B1-901F640F5155}", // Open in Terminal
];

/// NVIDIA's panel, where it is installed: its own entry appears only in Explorer.
const NVIDIA: &str =
    "shell:AppsFolder\\NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj!NVIDIACorp.NVIDIAControlPanel";

#[derive(Default)]
pub struct DeskMenu {
    nodes: Vec<Node>,
    read: bool,
    rx: Option<Receiver<Vec<Node>>>,
    /// What each entry from [`FIRST`] on does.
    commands: Vec<Command>,
}

#[derive(Clone)]
enum Command {
    Shell(Picked),
    Line(String),
}

/// Ids of Files' own commands the menu uses.
pub struct Ids {
    pub new_folder: usize,
    pub new_text: usize,
    pub new_link: usize,
    pub paste: usize,
    pub undo: usize,
    pub refresh: usize,
    pub terminal: usize,
    pub display: usize,
    pub personalize: usize,
    pub gadgets: usize,
}

/// How the desktop is now.
pub struct Now {
    /// How big the icons are.
    pub icon: i32,
    /// They are shown, and stay lined up.
    pub icons: bool,
    pub auto: bool,
    pub can_paste: bool,
    pub can_undo: bool,
}

/// In this process: only its helper does ([`crate::aside`]).
pub fn read() -> Vec<Node> {
    let _com = crow_win32::com::init_sta();
    let mut v = crow_win32::shellmenu::background()
        .inspect_err(|e| eprintln!("the desktop's menu: {e}"))
        .unwrap_or_default();
    let named = v.iter().any(|n| n.label == "NVIDIA Control Panel");
    if !named && let Some(image) = crow_win32::files::thumbnail(NVIDIA, 32) {
        let at = v
            .iter()
            .position(|n| n.label.starts_with("NVIDIA"))
            .map_or(v.len(), |i| i + 1);
        v.insert(
            at,
            Node {
                label: "NVIDIA Control Panel".into(),
                image: Some(image),
                command: Some(NVIDIA.into()),
                ..Default::default()
            },
        );
    }
    v
}

impl DeskMenu {
    /// Reads the shell's entries on a worker; `msg` is posted to `win` when they are there.
    pub fn start(&mut self, win: Win, msg: u32) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("desktop-menu".into())
            .spawn(move || {
                if tx.send(Aside::default().menu(read)).is_ok() {
                    win.post(msg, 0, 0);
                }
            });
        if spawned.is_ok() {
            self.rx = Some(rx);
        }
    }

    /// Takes the worker's result.
    pub fn take(&mut self) {
        if let Some(nodes) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.nodes = nodes;
            self.read = true;
            self.rx = None;
        }
    }

    pub fn ready(&self) -> bool {
        self.read
    }

    /// Reads synchronously (snapshots).
    pub fn read_now(&mut self) {
        self.nodes = read();
        self.read = true;
    }

    /// The whole menu.
    pub fn entries(&mut self, r: &Renderer, ids: &Ids, now: &Now) -> Vec<Entry> {
        let icon = now.icon;
        self.commands.clear();
        let plain = |id, glyph, label: &str, checked, enabled| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked,
            enabled,
        };
        let sub = |glyph, label: &str, entries| Entry::Sub {
            glyph,
            picture: None,
            label: label.into(),
            entries,
        };
        let mut out = vec![
            sub(
                '\u{E8A9}',
                "View",
                vec![
                    plain(LARGE, ' ', "Large icons", icon == 96, now.icons),
                    plain(MEDIUM, ' ', "Medium icons", icon == 48, now.icons),
                    plain(SMALL, ' ', "Small icons", icon == 32, now.icons),
                    Entry::Separator,
                    plain(AUTO, ' ', "Auto arrange icons", now.auto, now.icons),
                    Entry::Separator,
                    plain(ICONS, ' ', "Show desktop icons", now.icons, true),
                ],
            ),
            sub(
                '\u{E8CB}',
                "Sort by",
                vec![
                    plain(BY_NAME, ' ', "Name", false, now.icons),
                    plain(BY_SIZE, ' ', "Size", false, now.icons),
                    plain(BY_TYPE, ' ', "Item type", false, now.icons),
                    plain(BY_DATE, ' ', "Date modified", false, now.icons),
                ],
            ),
            plain(ids.refresh, '\u{E72C}', "Refresh", false, true),
            Entry::Separator,
            plain(ids.paste, '\u{E77F}', "Paste", false, now.can_paste),
            plain(ids.undo, '\u{E7A7}', "Undo", false, now.can_undo),
            Entry::Separator,
        ];
        // The shell's "New" menu goes into ours.
        let mut fresh = vec![
            plain(ids.new_folder, '\u{E8F4}', "Folder", false, true),
            plain(ids.new_text, '\u{E8A5}', "Text document", false, true),
            plain(ids.new_link, '\u{E71B}', "Shortcut…", false, true),
        ];
        let nodes = std::mem::take(&mut self.nodes);
        for n in &nodes {
            let is_new = n
                .sub
                .iter()
                .any(|x| x.verb.eq_ignore_ascii_case("NewFolder"));
            if is_new {
                for x in &n.sub {
                    let have = ["NewFolder", "NewLink", ".txt"].contains(&x.verb.as_str());
                    if !have && !(x.separator && fresh.len() <= 2) {
                        fresh.extend(self.entry(r, x, std::slice::from_ref(&n.label)));
                    }
                }
            } else if !OURS.iter().any(|v| v.eq_ignore_ascii_case(&n.verb)) {
                let after_line = matches!(out.last(), Some(Entry::Separator));
                if !(n.separator && after_line) {
                    out.extend(self.entry(r, n, &[]));
                }
            }
        }
        self.nodes = nodes;
        if !matches!(out.last(), Some(Entry::Separator)) {
            out.push(Entry::Separator);
        }
        out.push(sub('\u{E710}', "New", fresh));
        out.push(Entry::Separator);
        out.push(plain(
            ids.terminal,
            '\u{E756}',
            "Open in Terminal",
            false,
            true,
        ));
        out.push(plain(
            ids.display,
            '\u{E7F4}',
            "Display settings",
            false,
            true,
        ));
        out.push(plain(ids.gadgets, '\u{ECAA}', "Gadgets", false, true));
        out.push(plain(
            ids.personalize,
            '\u{E771}',
            "Personalize",
            false,
            true,
        ));
        out
    }

    /// One of the shell's entries, in the submenus called `above`.
    fn entry(&mut self, r: &Renderer, n: &Node, above: &[String]) -> Option<Entry> {
        if n.separator {
            return Some(Entry::Separator);
        }
        let picture = n.image.as_ref().and_then(|b| {
            let p = Pixels {
                width: b.width,
                height: b.height,
                data: b.data.clone(),
            };
            let img = r.image_from_pixels(&p, 96.0).ok()?;
            Some(Picture(Rc::new(img)))
        });
        let mut labels = above.to_vec();
        labels.push(n.label.clone());
        if !n.sub.is_empty() {
            let entries = n.sub.iter().filter_map(|x| self.entry(r, x, &labels));
            let entries: Vec<Entry> = entries.collect();
            return Some(Entry::Sub {
                glyph: ' ',
                picture,
                label: n.label.clone(),
                entries,
            });
        }
        let command = match &n.command {
            Some(line) => Command::Line(line.clone()),
            None if n.id != 0 => Command::Shell(Picked {
                id: n.id,
                labels,
                verb: n.verb.clone(),
            }),
            None => return None,
        };
        self.commands.push(command);
        Some(Entry::Rich {
            id: FIRST + self.commands.len() - 1,
            glyph: ' ',
            picture,
            label: n.label.clone(),
            checked: n.checked,
            enabled: !n.disabled,
        })
    }

    /// Runs the shell's entry `id` on a worker (it may show windows of its own); `done` is told
    /// what went wrong.
    pub fn run(&self, owner: Hwnd, id: usize, done: impl FnOnce(Option<String>) + Send + 'static) {
        let Some(command) = id
            .checked_sub(FIRST)
            .and_then(|i| self.commands.get(i))
            .cloned()
        else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("desktop-command".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let words = |e: crow_win32::Error| e.message().trim_end().to_string();
                let r = match &command {
                    Command::Shell(p) => {
                        let here = || {
                            crow_win32::shellmenu::invoke_background(Some(owner), p).map_err(words)
                        };
                        Aside::default().invoke(&[], p, owner, here)
                    }
                    Command::Line(l) if l.starts_with("shell:") => {
                        crow_win32::shell::open(l).map_err(words)
                    }
                    Command::Line(l) => {
                        let (program, args) = crow_win32::installed::split_command(l);
                        crow_win32::shell::run(&program, &args).map_err(words)
                    }
                };
                if let Err(e) = &r {
                    eprintln!("the desktop's menu: {e}");
                }
                done(r.err().map(|e| format!("That didn't work: {e}")));
            });
        if let Err(e) = spawned {
            eprintln!("the desktop's menu: {e}");
        }
    }
}
