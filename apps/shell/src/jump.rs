//! Jump lists: what an app's menu on the dock offers besides the app itself. Files the user
//! pinned to it, files it opened lately, for CrowShell's own apps places to start at, and what
//! other apps put on theirs ("New private window"; `crow_win32::jumplist`).
//!
//! The files come from Windows' list of the app's documents (`crow_win32::appid`) or, for an
//! app Windows has none of, from the shortcuts in the Recent folder to files it opens. That
//! reads the disk, so a worker does, and the menu opens when it is done (or without them,
//! after a moment).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use crow_render::{Pixels, Renderer};
use crow_ui::menu::{Entry, Picture};
use crow_win32::jumplist::{self, Group, Link};
use crow_win32::shell::Bgra;
use crow_win32::{Hwnd, Win, appid, files};

use crate::{App, TIMER_JUMP};

/// To the dock: the worker is done.
pub const READY: u32 = crow_win32::msg::WM_APP + 170;

/// The menu's items, after the first: files to open, to pin or unpin, and tasks.
pub const OPEN: usize = 2000;
pub const PIN: usize = 2200;
pub const TASK: usize = 2400;
/// What another app put on its list.
pub const LINK: usize = 2600;
const END: usize = 2800;

/// How long the menu may wait for the files.
pub const WAIT_MS: u32 = 350;
const RECENT: usize = 8;
const PINS: usize = 10;
/// How many shortcuts of the Recent folder are looked at.
const LOOK: usize = 60;
const ICON: u32 = 16;
/// A longer title ends in dots.
const TITLE: usize = 48;

/// What there is to start at in CrowShell's apps: label, icon, command line.
type Tasks = &'static [(&'static str, char, &'static str)];

const TASKS: [(&str, Tasks); 7] = [
    (
        "crowshell-colors.exe",
        &[("Pick a color", '\u{EF3C}', "--pick")],
    ),
    (
        "crowshell-files.exe",
        &[
            ("Documents", '\u{E8A5}', "shell:Personal"),
            ("Downloads", '\u{E896}', "shell:Downloads"),
            ("Pictures", '\u{E91B}', "shell:My Pictures"),
            ("Recycle Bin", '\u{E74D}', "shell:RecycleBinFolder"),
        ],
    ),
    (
        "crowshell-settings.exe",
        &[
            ("Display", '\u{E7F4}', "display"),
            ("Sound", '\u{E767}', "sound"),
            ("Devices & printers", '\u{E749}', "printers"),
            ("Bluetooth & devices", '\u{E702}', "bluetooth"),
            ("Personalization", '\u{E771}', "personalization"),
            ("Dock", '\u{E75B}', "dock"),
            ("Windows Update", '\u{E895}', "windows-update"),
        ],
    ),
    (
        "crowshell-manage.exe",
        &[
            ("Devices", '\u{E772}', "devices"),
            ("Events", '\u{E7BA}', "events"),
            ("Scheduled tasks", '\u{E823}', "tasks"),
            ("Disks", '\u{EDA2}', "disks"),
            ("Environment", '\u{E756}', "environment"),
        ],
    ),
    (
        "crowshell-terminal.exe",
        &[
            ("PowerShell", '\u{E756}', "pwsh"),
            ("Command Prompt", '\u{E756}', "cmd"),
        ],
    ),
    (
        "crowshell-gadgets.exe",
        &[("All gadgets", '\u{ECAA}', "--gallery")],
    ),
    (
        "crowshell-notes.exe",
        &[
            ("New note", '\u{E710}', "--new"),
            ("All notes", '\u{E8FD}', "--list"),
        ],
    ),
];

/// A file on the list.
pub struct Doc {
    path: PathBuf,
    icon: Option<Bgra>,
    pinned: bool,
}

/// What goes on a menu.
#[derive(Default)]
pub struct List {
    docs: Vec<Doc>,
    groups: Vec<Group>,
}

/// The menu about to open.
pub struct Pending {
    rx: Receiver<List>,
    item: String,
    /// The dock it was asked for on, if not the main one.
    mirror: Option<usize>,
}

#[derive(Default)]
pub struct Jump {
    pending: Option<Pending>,
    /// What the open menu offers.
    docs: Vec<(PathBuf, bool)>,
    links: Vec<Link>,
    program: Option<String>,
}

fn pins_file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("jump-pins.txt"),
    )
}

/// The pinned files: the program's path in lower case, and the file's.
fn parse_pins(text: &str) -> Vec<(String, PathBuf)> {
    text.trim_start_matches('\u{FEFF}')
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(program, file)| (program.trim().to_lowercase(), PathBuf::from(file.trim())))
        .collect()
}

fn load_pins() -> Vec<(String, PathBuf)> {
    pins_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_pins(&t))
        .unwrap_or_default()
}

/// Pins a file to a program, or unpins it.
fn toggle_pin(program: &str, file: &Path) {
    let program = program.to_lowercase();
    let mut pins = load_pins();
    let before = pins.len();
    pins.retain(|(p, f)| !(*p == program && f == file));
    if pins.len() == before {
        pins.push((program, file.to_path_buf()));
    }
    let text: String = pins
        .iter()
        .map(|(p, f)| format!("{p}\t{}\n", f.display()))
        .collect();
    if let Some(p) = pins_file()
        && let Err(e) = std::fs::write(&p, text)
    {
        eprintln!("pinned files not saved: {e}");
    }
}

/// The program that opens files like this one.
fn opener(ext: &str) -> Option<String> {
    let assoc = format!(".{ext}");
    crow_win32::handlers::chosen(&assoc)
        .or_else(|| crow_win32::defaults::default_app(&assoc)?.1)
        .map(|p| p.to_lowercase())
}

/// The files in the Recent folder that `program` opens, newest first.
fn recent_of(program: &str) -> Vec<PathBuf> {
    let Some(dir) = files::known_folder(files::Known::Recent) else {
        return Vec::new();
    };
    let program = program.to_lowercase();
    let files_app = program.ends_with("\\crowshell-files.exe");
    let mut links: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "lnk"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    links.sort_by_key(|l| std::cmp::Reverse(l.0));
    let mut openers: std::collections::HashMap<String, bool> = Default::default();
    let mut found: Vec<PathBuf> = Vec::new();
    for (_, link) in links.into_iter().take(LOOK) {
        let Some(to) = files::link_target(&link) else {
            continue;
        };
        let wanted = match to.extension() {
            // A folder, or a file of no type.
            _ if to.is_dir() => files_app,
            None => false,
            Some(x) => {
                let x = x.to_string_lossy().to_lowercase();
                *openers
                    .entry(x)
                    .or_insert_with_key(|x| opener(x).is_some_and(|p| p == program))
                    && to.is_file()
            }
        };
        if wanted && !found.contains(&to) {
            found.push(to);
            if found.len() == RECENT {
                break;
            }
        }
    }
    found
}

/// Everything for one app's menu. Blocks: on the worker.
fn read(program: Option<&str>, window: Option<Hwnd>) -> List {
    let Some(program) = program else {
        return List::default();
    };
    let id = window
        .and_then(|h| appid::of_window(h).or_else(|| appid::of_process(h.process_id()?)))
        .unwrap_or_else(|| appid::of_program(program));
    let mine = program.to_lowercase();
    let pinned: Vec<PathBuf> = load_pins()
        .into_iter()
        .filter(|(p, f)| *p == mine && f.exists())
        .map(|(_, f)| f)
        .take(PINS)
        .collect();
    let mut recent = appid::documents(&id, (RECENT + PINS) as u32);
    if recent.is_empty() {
        recent = recent_of(program);
    }
    recent.retain(|f| !pinned.contains(f));
    recent.truncate(RECENT);
    let doc = |path: PathBuf, pinned: bool| Doc {
        icon: files::icon(&path.to_string_lossy(), ICON),
        path,
        pinned,
    };
    let pinned = pinned.into_iter().map(|p| doc(p, true));
    let recent = recent.into_iter().map(|p| doc(p, false));
    List {
        docs: pinned.chain(recent).collect(),
        // Ours are known without reading.
        groups: match tasks_of(Some(program)).is_empty() {
            true => jumplist::of_app(&id),
            false => Vec::new(),
        },
    }
}

/// A title that fits in a menu.
fn short(title: &str) -> String {
    let line = title.split(['\r', '\n']).next().unwrap_or_default().trim();
    match line.char_indices().nth(TITLE) {
        Some((at, _)) => format!("{}\u{2026}", line[..at].trim_end()),
        None => line.to_string(),
    }
}

fn tasks_of(program: Option<&str>) -> Tasks {
    let name = program
        .and_then(|p| p.rsplit('\\').next())
        .unwrap_or_default();
    TASKS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map_or(&[], |(_, t)| t)
}

/// The menu's entries for files and tasks.
fn entries(r: &Renderer, list: &List, program: Option<&str>) -> Vec<Entry> {
    let docs = &list.docs;
    let mut v = Vec::new();
    let mut last = None;
    for (i, d) in docs.iter().enumerate() {
        if last != Some(d.pinned) {
            let name = if d.pinned { "Pinned" } else { "Recent" };
            v.push(Entry::Header(name.into()));
            last = Some(d.pinned);
        }
        let picture = d.icon.as_ref().and_then(|b| {
            let pixels = Pixels {
                width: b.width,
                height: b.height,
                data: b.data.clone(),
            };
            let dpi = 96.0 * b.width as f32 / ICON as f32;
            let img = r.image_from_pixels(&pixels, dpi).ok()?;
            Some(Picture(std::rc::Rc::new(img)))
        });
        let name = d.path.file_name().unwrap_or(d.path.as_os_str());
        v.push(Entry::Pinnable {
            id: OPEN + i,
            pin: PIN + i,
            pinned: d.pinned,
            picture,
            label: name.to_string_lossy().into_owned(),
        });
    }
    let tasks = tasks_of(program);
    if !tasks.is_empty() {
        v.push(Entry::Header("Tasks".into()));
    }
    for (i, (label, glyph, _)) in tasks.iter().enumerate() {
        v.push(Entry::Item {
            id: TASK + i,
            glyph: *glyph,
            label: (*label).into(),
            danger: false,
        });
    }
    let mut id = LINK;
    for g in &list.groups {
        let name = if g.name.is_empty() { "Tasks" } else { &g.name };
        v.push(Entry::Header(short(name)));
        for l in g.links.iter().take(END - LINK) {
            let picture = jumplist::picture(l, ICON)
                .and_then(|i| r.image_from_icon(&i).ok())
                .map(|img| Picture(std::rc::Rc::new(img)));
            v.push(Entry::Rich {
                id,
                glyph: '\u{E8A7}',
                picture,
                label: short(&l.title),
                checked: false,
                enabled: id < END,
            });
            id += 1;
        }
    }
    v
}

impl App {
    /// Opens the menu of the dock's app `i`, once it is known which files go on it.
    pub(crate) fn jump_list(&mut self, win: Win, i: usize) {
        let Some(app) = self.dock.apps.items.get(i) else {
            return;
        };
        let (tx, rx) = channel();
        let program = app.path.clone();
        let window = app.windows.first().copied();
        self.jump.pending = Some(Pending {
            rx,
            item: app.id(),
            mirror: self.input_from,
        });
        let started = std::thread::Builder::new()
            .name("jump-list".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let _ = tx.send(read(program.as_deref(), window));
                win.post(READY, 0, 0);
            });
        match started {
            Ok(_) => win.set_timer(TIMER_JUMP, WAIT_MS),
            Err(_) => self.open_jump_list(win),
        }
    }

    /// The files are known, or it has been long enough.
    pub(crate) fn open_jump_list(&mut self, win: Win) {
        win.kill_timer(TIMER_JUMP);
        let Some(p) = self.jump.pending.take() else {
            return;
        };
        let list = p.rx.try_recv().unwrap_or_default();
        let found = self.dock.apps.items.iter().position(|a| a.id() == p.item);
        let Some(i) = found else {
            return;
        };
        let program = self.dock.apps.items[i].path.clone();
        let files = entries(&self.dock.renderer, &list, program.as_deref());
        let links = list.groups.into_iter().flat_map(|g| g.links);
        self.jump.links = links.collect();
        self.jump.docs = list.docs.into_iter().map(|d| (d.path, d.pinned)).collect();
        self.jump.program = program;
        self.on_dock(p.mirror, |app| app.app_menu(win, i, files));
    }

    /// Whether a picked item was the jump list's, and then does it.
    pub(crate) fn jump_pick(&mut self, id: usize) -> bool {
        if !(OPEN..END).contains(&id) {
            return false;
        }
        let program = self.jump.program.clone().unwrap_or_default();
        if id >= LINK {
            if let Some(l) = self.jump.links.get(id - LINK)
                && let Err(e) = crow_win32::shell::run(&l.program, &l.args)
            {
                crate::failed(&l.program, &e);
            }
        } else if id >= TASK {
            if let Some((_, _, args)) = tasks_of(Some(&program)).get(id - TASK)
                && let Err(e) = crow_win32::shell::run(&program, &place(args))
            {
                crate::failed(args, &e);
            }
        } else if id >= PIN {
            if let Some((file, _)) = self.jump.docs.get(id - PIN) {
                toggle_pin(&program, file);
            }
        } else if let Some((file, _)) = self.jump.docs.get(id - OPEN)
            && let Err(e) = open_with(&program, file)
        {
            crate::failed(&file.to_string_lossy(), &e);
        }
        true
    }

    /// Whether a tile is being dragged away from the dock, toward the middle of the screen:
    /// that opens its menu, as in Windows 7.
    pub(crate) fn pulled_out(&self, from: (f32, f32), to: (f32, f32)) -> bool {
        use crow_config::Edge;
        const FAR: f32 = 18.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let (out, along) = match self.shape.edge {
            Edge::Bottom => (-dy, dx),
            Edge::Top => (dy, dx),
            Edge::Left => (dx, dy),
            Edge::Right => (-dx, dy),
        };
        out > FAR && out > 1.5 * along.abs()
    }
}

/// Where Files should start, for what it knows by a name of the shell's.
fn place(args: &str) -> String {
    use files::Known;
    let known = match args {
        "shell:Personal" => Known::Documents,
        "shell:Downloads" => Known::Downloads,
        "shell:My Pictures" => Known::Pictures,
        _ => return args.to_string(),
    };
    files::known_folder(known).map_or(args.to_string(), |p| format!("\"{p}\""))
}

/// Opens a file with the app whose menu it is on, as Windows' taskbar does.
pub(crate) fn open_with(program: &str, file: &Path) -> crow_win32::Result<()> {
    let file = file.to_string_lossy();
    // A packaged app's program is not to be started by its path.
    if program.is_empty() || program.to_lowercase().contains("\\windowsapps\\") {
        return crow_win32::shell::open(&file);
    }
    crow_win32::shell::run(program, &format!("\"{file}\""))
}

/// A menu as it would open for the first pinned app, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let program = crate::companion_path("crowshell-files.exe");
    let mut list = read(program.as_deref(), None);
    if list.docs.is_empty() {
        list.docs = ["Holiday.docx", "Budget.xlsx"]
            .iter()
            .map(|n| Doc {
                path: PathBuf::from(n),
                icon: files::icon(n, ICON),
                pinned: n.starts_with('H'),
            })
            .collect();
    }
    let mut v = vec![Entry::Header("Files".into())];
    // CROWSHELL_SNAPSHOT_JUMP: the list of the app with this id.
    if let Ok(id) = std::env::var("CROWSHELL_SNAPSHOT_JUMP") {
        list.groups = jumplist::of_app(&id);
    }
    v.extend(entries(&r, &list, Some("crowshell-files.exe")));
    v.push(Entry::Separator);
    v.push(Entry::Item {
        id: 1,
        glyph: '\u{E710}',
        label: "New window".into(),
        danger: false,
    });
    crow_ui::menu::snapshot_of(path, v, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_files_are_by_program() {
        let p = parse_pins("C:\\App.exe\tD:\\a b.txt\nnonsense\nC:\\B.exe\tE:\\c\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], ("c:\\app.exe".into(), PathBuf::from("D:\\a b.txt")));
    }

    #[test]
    fn long_titles_end_in_dots() {
        assert_eq!(short("New window"), "New window");
        assert_eq!(short(" One\r\nTwo"), "One");
        let long = short(&"\u{E9}".repeat(100));
        assert_eq!(long.chars().count(), TITLE + 1);
    }

    #[test]
    fn our_apps_have_tasks() {
        assert!(!tasks_of(Some("C:\\x\\crowshell-settings.exe")).is_empty());
        assert!(tasks_of(Some("C:\\x\\notepad.exe")).is_empty());
        for (_, t) in TASKS {
            assert!(t.len() <= END - TASK);
        }
    }
}
