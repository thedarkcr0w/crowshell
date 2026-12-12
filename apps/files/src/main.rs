//! CrowShell Files: a native file browser (spec §6, File Explorer replacement, standalone).
//!
//! A Mica window with a sidebar (home, known folders, drives with free space), back / forward /
//! up / refresh, a clickable breadcrumb path, a filter field, and a sortable details list with
//! the shell's own icons and type names. Double-click or Enter opens files with their default
//! app and enters folders. Right-click for Open, Cut, Copy, Paste, Rename, Copy path,
//! Properties and Delete, or on empty space for New folder, Paste and Undo. The folder
//! refreshes itself when its contents change (a change notification on a worker thread; no
//! polling).
//!
//! Hidden items: the menu's "Show hidden items" (or Ctrl+H) lists hidden and system items,
//! dimmed; the choice is saved (`files.show_hidden` in CrowShell's settings) for every window.
//!
//! Keys as in Explorer: Ctrl+N new window, Alt+Enter Properties, Ctrl+Shift+C copy as path,
//! Ctrl+D delete, F2 rename (Tab goes on to the next file; `naming`), Ctrl+Z undo (deletes
//! included: the items come back from the Recycle Bin), Ctrl+Y redo, Shift and Ctrl with the
//! arrow keys (`select`), Ctrl+F the filter, Ctrl+1 to 9 tabs, F11 (`keys`).
//!
//! What is typed into the path bar may be a folder, a program ("cmd") or an address (`goto`);
//! into the filter, "*.jpg", `kind:music`, `size:>10mb` and the like (`query`).
//!
//! This PC and other computers ("\\server") are places with drives and shared folders
//! (`pc`).
//!
//! Selection and file operations work as in Explorer: Ctrl+click and Shift+click select
//! several, Ctrl+A selects all; Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste files (the same
//! clipboard format as Explorer, so files move between the two and into other apps); F2
//! renames in place; Delete recycles and Shift+Delete deletes for good after asking;
//! Ctrl+Shift+N makes a new folder; Ctrl+Z undoes a rename, new folder, copy or move. Copies,
//! moves and deletes run on threads of their own and show in one window with their progress
//! and questions (`transfer`).
//!
//! Drag and drop: files dragged in from Explorer, a browser or anywhere else drop into the
//! folder shown or onto a folder row or sidebar place (highlighted while over it; move on the
//! same drive, copy across drives, Ctrl copies, Shift moves, as in Explorer). Selected items
//! drag out to other apps and to Explorer; the drag runs on its own thread (`SHDoDragDrop`
//! has a modal loop, which must not run in this window's handler). With the right button it
//! is asked what to do; tabs and folders open while something is held over them (`drag`);
//! dropped on a program, files open with it (`acts`).
//!
//! Recycle Bin (sidebar): what was deleted, from where and when; Restore, Delete permanently,
//! Restore all and Empty Recycle Bin (the items' own shell verbs and `SHEmptyRecycleBinW`, on
//! the worker). Dropping files on the sidebar's Recycle Bin recycles them.
//!
//! Pinned folders: "Pin to sidebar" on a folder adds it to the sidebar's Pinned section
//! (saved, `pins`); right-click a pin to unpin it. Files can be dropped on pins too.
//!
//! More options (context menu): the shell's own menu for the selection, with what apps add
//! to Explorer's (7-Zip, Git, "Open with Code", Send to...), read and run on a worker
//! (`crow_win32::shellmenu`) and shown in Files' menu.
//!
//! Search: the filter field matches the folder shown as you type; Enter then searches every
//! subfolder too (`deep`, on a worker; results stream in with their location; Esc goes back).
//!
//! Recent (sidebar): the files and folders opened lately, from Windows' Recent shortcuts,
//! newest first; the entries are the real files (open, copy, drag out work), with Open file
//! location and Remove from Recent (Delete here removes the entry, never the file).
//!
//! Desktop mode (`--desktop`, `desktop.rs`): the wallpaper and the desktop's icons on a
//! window that covers the main display below every other window, with this app's selection,
//! menus, file operations and drag and drop.
//!
//! ```text
//! crowshell-files --desktop                  # the desktop (one per session)
//! crowshell-files [folder]                   # open the window
//! crowshell-files --search [folder]          # with the filter field to type in (Win+F)
//! crowshell-files --snapshot out.png [folder] # render offscreen to a PNG and exit
//! ```
//!
//! Tabs: "+", Ctrl+T, a middle click on a folder (opens behind) or "Open in new tab"; Ctrl+W or
//! the tab's close button closes, Ctrl+Tab / Ctrl+Shift+Tab switch. They can be dragged to
//! another place, or out of the window. Each tab keeps its folder, history, sort, view and
//! Disk usage mode. The preview pane (toolbar) shows the selection.
//!
//! The Disk usage switch at the bottom of the sidebar (off at start) shows each folder opened
//! as a WinDirStat-style analysis instead of a file list.

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod acts;
mod analyze;
mod analyze_view;
mod archive;
mod aside;
mod changes;
mod cols;
mod deep;
mod desk;
mod desk_menu;
mod desktop;
mod drag;
mod facts;
mod fields;
mod fileops;
#[cfg(test)]
mod fingers;
mod fresh;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
mod goto;
mod groups;
mod held;
mod import;
mod item_menu;
mod keys;
mod listing;
mod measure;
mod naming;
mod openwith;
mod options;
mod pathbar;
mod pc;
mod phone;
mod pick;
mod pins;
mod places;
mod preview;
mod props;
mod query;
mod rename;
mod rich;
mod rows;
mod said;
mod scroll;
mod select;
mod sendto;
mod shutdown;
mod spot;
mod stamped;
mod strip;
mod thumbs;
mod transfer;
mod tree;
mod typed;
mod worker;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, LayeredParts, Pixels, Rect, Renderer, Surface,
    TextStyle, kept,
};
use crow_ui::caption::Caption;
use crow_ui::menu;
use crow_win32::copying;
use crow_win32::dwm;
use crow_win32::files::{self, Known};
use crow_win32::msg::{self, *};
use crow_win32::netdrives;
use crow_win32::{
    Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi, trace,
};

use listing::{Entry, Sort};
use options::{Options, ViewMode};
use stamped::Stamped;

const CLASS: &str = "CrowShell.Files";
const PICK_CLASS: &str = "CrowShell.Pick";
const MENU_CLASS: &str = "CrowShell.Files.Menu";
/// Posted by the folder watcher.
const FOLDER_CHANGED: u32 = WM_APP + 1;
/// Posted by the thumbnail worker.
const THUMB_READY: u32 = WM_APP + 2;
/// The disk usage scan made progress or finished.
const ANALYZE_PROGRESS: u32 = WM_APP + 3;
/// A copy, move or delete finished on the file operation worker.
const FILEOP_DONE: u32 = WM_APP + 4;
/// The drop target's highlight changed or something was dropped (`crow_win32::dragdrop`).
const DROP_EVENT: u32 = WM_APP + 5;
/// A drag out of this window ended (posted by its thread).
const DRAG_DONE: u32 = WM_APP + 6;
/// The desktop's menu was read.
const DESK_MENU: u32 = WM_APP + 9;
/// The subfolder search found more, or finished.
const SEARCH_PROGRESS: u32 = WM_APP + 7;
/// The shell menu for "More options" was read.
const SHELL_MENU_READY: u32 = WM_APP + 8;
/// A folder was chosen to copy or move files to.
const SEND: u32 = WM_APP + 12;
/// The kinds of new documents were read.
const TEMPLATES: u32 = WM_APP + 13;
/// Something was found out about files ([`facts`]).
const FACTS_READY: u32 = WM_APP + 11;
/// The details strip's fields were read or written (`fields`).
const FIELDS_READY: u32 = WM_APP + 29;
/// Posted when the drives have been read again.
const DRIVES_READY: u32 = WM_APP + 10;
/// A drive was ejected, or not: what [`EJECTED_NOTE`] says.
const EJECTED: u32 = WM_APP + 14;
/// An archive was read.
const ARCHIVE_READY: u32 = WM_APP + 15;
/// A phone said what is on it.
const PHONE_READY: u32 = WM_APP + 16;
/// Posted when the first frame was drawn: what can wait is started.
const SETTLE: u32 = WM_APP + 17;
/// There are icons still to be read ([`Model::ensure_icons`]).
const MORE_ICONS: u32 = WM_APP + 19;
/// Posted to the desktop: something went to the Recycle Bin, or left it.
const BIN: u32 = WM_APP + 20;
/// The folder that is shown was read again on a thread.
const FRESH: u32 = WM_APP + 23;
/// What a new shortcut is to lead to was chosen.
const LINK: u32 = WM_APP + 24;
/// The Recycle Bin or Recent was read.
const PLACE_READY: u32 = WM_APP + 25;
/// Where what was typed into the path bar leads was found out on a thread.
const GOTO_READY: u32 = WM_APP + 26;
/// The tree in the sidebar read a folder ([`tree`]).
const TREE_READY: u32 = WM_APP + 27;
/// Windows' preview handler showed the selection, or could not (`crow_win32::previewhost`).
const RICH_READY: u32 = WM_APP + 28;
static EJECTED_NOTE: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

/// Says what went wrong on a worker, in the window [`EJECTED`] is posted to next.
fn say_later(e: String) {
    if let Ok(mut n) = EJECTED_NOTE.lock() {
        *n = Some((e, true));
    }
}
/// Sent to every window when devices come and go.
/// <https://learn.microsoft.com/en-us/windows/win32/devio/wm-devicechange>
const WM_DEVICECHANGE: u32 = 0x0219;
/// What it is about (wparam): a drive or such is there, is gone, or something changed.
const DEVICES: [usize; 3] = [0x8000, 0x8004, 0x0007];
/// Menu ids from this one up are shell menu commands (by index).
/// How far the mouse moves with the button down before a drag starts, in pixels at 96 DPI
/// (Windows' default `SM_CXDRAG` is 4).
const DRAG_START_DIPS: f32 = 5.0;
/// Coalesces bursts of change notifications into one reload.
const TIMER_RELOAD: usize = 1;
/// One-shot, desktop mode: the pointer has come to rest.
const TIMER_PUT_AWAY: usize = 74;
const PUT_AWAY_MS: u32 = 1000;
const TIMER_SETTLE: usize = 4;
const RELOAD_DELAY_MS: u32 = 150;
const TIMER_DEVICES: usize = 3;
/// A device sends several messages, and its drive takes a moment to be ready.
const DEVICES_DELAY_MS: u32 = 700;

// Context menu item ids.
const MI_OPEN: usize = 1;
const MI_COPY_PATH: usize = 2;
const MI_PROPERTIES: usize = 3;
const MI_DELETE: usize = 4;
const MI_NEW_FOLDER: usize = 5;
const MI_REFRESH: usize = 6;
const MI_NEW_TAB: usize = 7;
const MI_TERMINAL: usize = 8;
const MI_CUT: usize = 9;
const MI_COPY: usize = 10;
const MI_PASTE: usize = 11;
const MI_RENAME: usize = 12;
const MI_UNDO: usize = 13;
const MI_RESTORE: usize = 14;
const MI_PURGE: usize = 15;
const MI_RESTORE_ALL: usize = 16;
const MI_EMPTY: usize = 17;
const MI_EXTRACT: usize = 18;
const MI_COMPRESS: usize = 19;
const MI_LOCATION: usize = 20;
const MI_FORGET: usize = 21;
const MI_MORE: usize = 22;
const MI_OPEN_WITH: usize = 23;
const MI_NEW_TEXT: usize = 24;
const MI_PIN: usize = 25;
const MI_UNPIN: usize = 26;
const MI_DISPLAY: usize = 27;
const MI_GADGETS: usize = 31;
const MI_PERSONALIZE: usize = 28;
const MI_HIDDEN: usize = 29;
const MI_VIEW: usize = 30;
const MI_EJECT: usize = 32;
/// An archive into the folder it is in, and into one that is chosen; showing what is in it.
const MI_EXTRACT_HERE: usize = 33;
const MI_EXTRACT_TO: usize = 34;
const MI_INSIDE: usize = 35;
const MI_PRINT: usize = 36;
const MI_ADMIN: usize = 37;
const MI_SHORTCUT: usize = 38;
const MI_PASTE_SHORTCUT: usize = 39;
const MI_NEW_WINDOW: usize = 40;
const MI_NETWORK_DRIVES: usize = 41;
const MI_NEW_LINK: usize = 42;
const MI_SELECT_ALL: usize = 43;
const MI_SELECT_NONE: usize = 44;
const MI_INVERT: usize = 53;

// "Send to", "New" and the folders of the path, by number.
const MI_COPY_TO: usize = 598;
const MI_MOVE_TO: usize = 599;
const MI_SEND: usize = 600;
const MI_TEMPLATE: usize = 640;
const MI_BESIDE: usize = 680;
const MI_UNGROUP: usize = 719;
const MI_JOIN: usize = 720;
// Menus of how a folder is shown: a view, an order, a group or a column, by number.
const MI_OPTIONS: usize = 799;
const MI_MODE: usize = 800;
const MI_SORT: usize = 810;
const MI_GROUP: usize = 840;
const MI_COLUMN: usize = 850;
/// Menu ids from this one up choose which files are shown.
const MI_FILTER: usize = 900;

/// The Recycle Bin's place in the sidebar and as the "folder" shown.
const RECYCLE_BIN: &str = "shell:RecycleBinFolder";

fn is_recycle_bin(p: &Path) -> bool {
    p.as_os_str() == RECYCLE_BIN
}

/// What the drives are under in the sidebar.
const HEAD_PC: &str = "This PC";

/// The place of Files' own settings.
const OPTIONS: &str = "crow:FolderOptions";

fn is_options(p: &Path) -> bool {
    p.as_os_str() == OPTIONS
}

/// The Recent view's place in the sidebar and as the "folder" shown.
const RECENT: &str = "shell:Recent";
/// At most this many recent items are listed.
const RECENT_MAX: usize = 300;

fn is_recent(p: &Path) -> bool {
    p.as_os_str() == RECENT
}

/// A view that is not a real folder (nothing can be pasted, made or renamed in it).
fn is_virtual(p: &Path) -> bool {
    is_recycle_bin(p)
        || is_recent(p)
        || is_options(p)
        || pc::holds_places(p)
        || groups::name_of(p).is_some()
        || phone::is_phone(p)
        || archive::inside(p)
}

/// A system time as a FILETIME (100 ns since 1601).
fn file_time(t: std::time::SystemTime) -> Option<u64> {
    let unix = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((unix.as_secs() + 11_644_473_600) * 10_000_000 + unix.subsec_nanos() as u64 / 100)
}

/// A folder's name as shown in tabs, the title and the filter field.
fn folder_label(p: &Path) -> String {
    if is_recycle_bin(p) {
        return "Recycle Bin".into();
    }
    if is_recent(p) {
        return "Recent".into();
    }
    if is_options(p) {
        return "Folder options".into();
    }
    if let Some(name) = groups::name_of(p) {
        return name.into();
    }
    if p.as_os_str() == phone::ROOT {
        return "Phones".into();
    }
    if pc::is_this_pc(p) {
        return "This PC".into();
    }
    if pc::is_server(p) {
        return p.to_string_lossy().trim_matches('\\').to_string();
    }
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

use crow_theme::window::{BASE_OPAQUE, BORDER, CARD, CARD_HOVER, SELECTED, SIDEBAR_TINT};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, MUTED, RED, TEXT};

// Layout, DIPs.
const SIDEBAR_W: f32 = 232.0;
const M: f32 = 16.0;
const TAB_Y: f32 = 8.0;
const TAB_H: f32 = 32.0;
const TAB_W: f32 = 210.0;
const BAR_Y: f32 = TAB_Y + TAB_H + 8.0;
const BAR_H: f32 = 36.0;
const COLS_Y: f32 = BAR_Y + BAR_H + 14.0;
const COLS_H: f32 = 30.0;
const STATUS_H: f32 = 36.0;
const SIDE_ROW: f32 = 34.0;

/// How far a folder in the sidebar's tree is moved in, at its depth.
fn indent(depth: u8) -> f32 {
    depth.min(7) as f32 * 12.0
}
const ICON: f32 = 20.0;
const SEARCH_W: f32 = 230.0;
const TILE_GAP: f32 = 6.0;
const NAV_BUTTONS: usize = 7;
/// The window gets no smaller than this.
const MIN_SIZE: (f32, f32) = (560.0, 320.0);

/// The toolbar in so much room: how many of its buttons there are, and how wide the path and
/// the filter beside it are. (Pure; unit tested.)
fn toolbar(room: f32) -> (usize, f32, f32) {
    const BETWEEN: f32 = 10.0;
    const PATH: f32 = 160.0;
    const FILTER: f32 = 110.0;
    let rest = |n: usize| room - n as f32 * 40.0 - 4.0 - BETWEEN;
    // The way back, forward and up stays.
    let n = (3..=NAV_BUTTONS).rev().find(|n| rest(*n) >= PATH + FILTER);
    let n = n.unwrap_or(3);
    let rest = rest(n).max(0.0);
    let filter = match rest < PATH + FILTER {
        true => rest * 0.45,
        false => (rest - PATH).clamp(FILTER, SEARCH_W),
    };
    (n, rest - filter, filter)
}
/// The box names are changed in on the desktop, as Windows draws it (dark).
const DESK_EDIT: Color = Color::rgba(32, 32, 32, 1.0);
const DESK_EDIT_EDGE: Color = Color::rgba(155, 155, 155, 1.0);
const DESK_EDIT_SELECTED: Color = Color::rgba(0, 120, 215, 1.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Nav {
    Back,
    Forward,
    Up,
    Refresh,
    NewFolder,
    ViewMode,
    Preview,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Side(usize),
    Nav(Nav),
    Crumb(usize),
    /// The folders beside the next one of the path.
    CrumbMore(usize),
    Column(Sort),
    Row(usize),
    /// The box to tick of a row.
    Tick(usize),
    /// A switch of the Folder options.
    Switch(usize),
    Analyze(analyze_view::Hit),
    /// The Disk usage switch at the bottom of the sidebar.
    DiskUsage,
    Tab(usize),
    TabClose(usize),
    NewTab,
    /// The strip for choosing files for another app.
    Pick(pick::Id),
    /// The path bar outside its folder buttons: click to edit the path.
    PathField,
    /// The filter field.
    Search,
    /// A line of what was typed into the path bar before ([`typed`]).
    Typed(usize),
    /// The bar along the list.
    Scroll,
    /// The left edge of a column.
    Edge(usize),
    /// A value in the details strip that can be changed ([`fields`]).
    Field(usize),
    /// Star 1 to 5 of a rating there.
    Star(usize, u32),
}

/// A tab that is not shown: where it was, so switching back restores it.
struct TabState {
    cwd: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    sort: Sort,
    descending: bool,
    mode: ViewMode,
    scroll: f32,
    selected: Option<PathBuf>,
    disk_mode: bool,
}

impl TabState {
    fn new(cwd: PathBuf, mode: ViewMode) -> Self {
        Self {
            mode,
            cwd,
            back: Vec::new(),
            forward: Vec::new(),
            sort: Sort::Name,
            descending: false,
            scroll: 0.0,
            selected: None,
            disk_mode: false,
        }
    }
}

struct Place {
    glyph: char,
    label: String,
    path: PathBuf,
    /// (free, total) bytes for drives.
    space: Option<(u64, u64)>,
    /// Where it is in the tree, while the sidebar is one ([`tree`]).
    twig: Option<tree::Twig>,
    /// A hidden folder in the tree.
    hidden: bool,
}

enum SideLine {
    Header(&'static str),
    Place(Place),
}

struct Styles {
    side: TextStyle,
    side_head: TextStyle,
    glyph: TextStyle,
    glyph_small: TextStyle,
    /// The stars of a rating.
    star: TextStyle,
    crumb: TextStyle,
    search: TextStyle,
    col: TextStyle,
    col_r: TextStyle,
    cell: TextStyle,
    cell_r: TextStyle,
    status: TextStyle,
    empty: TextStyle,
    tile: TextStyle,
    /// Names under the desktop's icons.
    desk: TextStyle,
    /// What the desktop has to say.
    said: TextStyle,
    /// The same while being changed: each line is placed on its own.
    desk_edit: TextStyle,
}

/// Text to be drawn. What turns the letters after it around is left out: with it, a program
/// called "cod\u{202E}fdp.exe" would read "codexe.pdf".
fn utf16(s: &str) -> Vec<u16> {
    let turns = |u: &u16| matches!(u, 0x202D | 0x202E);
    s.encode_utf16().filter(|u| !turns(u)).collect()
}

struct Model {
    renderer: Renderer,
    st: Styles,
    sidebar: Vec<SideLine>,
    drives: Vec<files::Drive>,
    /// Network drives that are kept, but not connected now.
    offline: Vec<netdrives::Drive>,
    cwd: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Stamped<Vec<Entry>>,
    error: Option<String>,
    /// The folder shown was found to be gone when it was read again.
    gone: bool,
    view: Stamped<Vec<usize>>,
    /// All entries in the order they were last put in: the stamp of the entries, and how.
    sorted: Option<(u64, listing::Order, Vec<usize>)>,
    query: String,
    sort: Sort,
    descending: bool,
    selected: Option<usize>,
    hover: Option<Hit>,
    scroll: f32,
    /// Icons by key: the extension for plain files, the full path for folders, programs,
    /// shortcuts and anything else that has its own icon.
    icons: HashMap<String, Option<Image>>,
    types: HashMap<String, String>,
    icon_px: u32,
    opaque: bool,
    /// A message for the status bar (result of the last action), and whether it is an error.
    note: Option<(String, bool)>,
    /// The path bar in edit mode.
    path_edit: Option<pathbar::PathEdit>,
    /// What was typed into it before.
    typed: typed::Typed,
    mode: ViewMode,
    /// Grid thumbnails by path; `None` when the shell had none. `pending` were requested.
    thumbs: HashMap<String, Option<Image>>,
    /// What each of them looks like (a hash), to know when one changed.
    thumb_looks: HashMap<String, u64>,
    pending: HashSet<String>,
    thumb_px: u32,
    /// The disk usage view of the current folder, while it is open.
    analysis: Option<analyze_view::Analysis>,
    /// Disk usage mode (the sidebar switch, off at start): the current folder is shown as an
    /// analysis instead of a file list, and each folder opened is analyzed.
    disk_mode: bool,
    /// The bar along the list is being dragged: how far below its top it was taken.
    bar_held: Option<f32>,
    /// The filter field has the keyboard, whatever typing does otherwise.
    searching: bool,
    /// Folders of tabs that were closed, the last at the end.
    closed: Vec<PathBuf>,
    /// Every tab; the active one's entry is a placeholder (its state is the model's own).
    tabs: Vec<TabState>,
    active: usize,
    /// The preview pane is open, and what it shows.
    preview_on: bool,
    preview: Option<preview::Info>,
    pst: preview::Styles,
    /// The selection when it is more than the focused entry (Ctrl+click, Shift+click,
    /// Ctrl+A). Empty: the selection is just `selected`.
    marked: Stamped<HashSet<PathBuf>>,
    /// How many of them are shown and their bytes, for the stamps of `marked`, the view and
    /// the entries.
    marked_sum: Cell<([u64; 3], (usize, u64))>,
    /// Where a Shift+click range starts.
    anchor: Option<usize>,
    /// A box being drawn around items with the mouse, from the top of the list (scrolled).
    band: Option<desk::Band>,
    /// Entries cut to the clipboard by this window, drawn dimmed until pasted.
    cut: HashSet<PathBuf>,
    /// An entry being renamed in place, and where in the list.
    rename: Option<rename::Rename>,
    rename_at: std::cell::Cell<Rect>,
    /// Folders one was in.
    trail: naming::Trail,
    /// What the list was sorted by before Recent was looked at.
    before_recent: Option<(Sort, bool)>,
    /// Ctrl+Z steps, newest last.
    undo: Vec<fileops::Undo>,
    /// What was undone, to do it again, and how many steps were left then.
    redo: Vec<(usize, fileops::Undo)>,
    /// The folder a drag from another place would drop into (highlighted).
    drop_hover: Option<PathBuf>,
    /// In the Recycle Bin: where each item (by parsing name) was deleted from.
    recycled_from: HashMap<PathBuf, String>,
    /// Bytes in the Recycle Bin of every drive (folders included), when Windows answered.
    recycle_bytes: Option<u64>,
    /// In Recent: the shortcut behind each entry (by target path), for removing it.
    recent_links: HashMap<PathBuf, PathBuf>,
    /// A search of the folder shown and its subfolders: its results are the entries.
    deep: Option<deep::Search>,
    /// Folders pinned to the sidebar.
    pins: Vec<PathBuf>,
    /// How far the sidebar is scrolled (it scrolls when its places don't fit).
    side_scroll: f32,
    /// The sidebar as a tree of folders, when it is one.
    tree: tree::Tree,
    /// Desktop mode: wallpaper and icons only (`desktop.rs`).
    desktop: bool,
    /// The wallpaper, covering the window, in desktop mode.
    wall: Option<Image>,
    /// Desktop mode without Explorer: only the icons are drawn, over whatever wallpaper is below.
    over_wallpaper: bool,
    /// Desktop mode: where the icons are, and whether none are shown.
    desk: desk::Desk,
    icons_off: bool,
    /// Desktop mode: the icons or names are others than those kept for the next start.
    unkept: bool,
    /// Icons of the last time, those of them to look at again, and whether there are others.
    kept_icons: HashMap<String, kept::Item>,
    recheck: Vec<(String, String)>,
    icons_new: bool,
    /// The arrow on shortcuts in lists, for pictures so big (pixels).
    arrow: (u32, Option<Image>),
    /// Where the desktop's icons go (the work area, client DIPs).
    desk_area: Rect,
    /// Hidden and system items are listed (saved setting `files.show_hidden`).
    show_hidden: bool,
    /// Files are chosen here for another app.
    pick: Option<pick::Pick>,
    /// How folders are shown.
    options: Options,
    /// What took a moment to find out about files.
    facts: facts::Facts,
    /// What the details strip says of the selection that can be changed.
    fields: fields::Fields,
    /// Where the rows begin, the groups' headings among them, and how long the list is.
    tops: Vec<f32>,
    heads: Vec<(f32, String)>,
    height: f32,
    /// The selected entry is to be scrolled into view.
    into_view: bool,
    /// The free space of a drive that may keep one waiting.
    space: RefCell<Option<fresh::Space>>,
    /// What was typed to find a file, and when.
    jump: Option<(String, std::time::Instant)>,
    /// What is in the archive that is shown.
    archive: Option<archive::Index>,
    /// An archive that takes a moment to read, and whether a thread is at it.
    reading: Option<(PathBuf, bool)>,
    /// One that can't be read, and why.
    unreadable: Option<(PathBuf, String)>,
    /// Something in an archive, or on a phone, is to be opened.
    look_inside: Option<PathBuf>,
    /// Phones and cameras that are plugged in.
    phones: Vec<String>,
    /// A folder on one that is to be read, and the one being read.
    phone_wanted: Option<PathBuf>,
    phone: Option<phone::Reading>,
    /// The Recycle Bin or Recent, while it is read.
    place: places::Reading,
}

/// Files whose icon depends on the file itself, not just its extension.
const OWN_ICON: &[&str] = &["exe", "lnk", "ico", "url", "msi", "appref-ms", "scr", "cpl"];

/// The desktop's icons and their names, kept for the next start; the arrow of shortcuts.
const KEPT_ICONS: &str = "desktop";
const KEPT_ARROW: &str = ":arrow";
/// The icons of files and folders, and the names of their types, as well.
const KEPT_FILE_ICONS: &str = "files";
const KEPT_TYPES: &str = "types";
const KEPT_MOST: usize = 400;
/// More icons are not held in memory (a folder of thousands of programs).
const ICONS_MOST: usize = 600;

/// Tells the pictures of icons apart.
fn look_of(data: Option<&[u8]>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

fn icon_key(e: &Entry) -> String {
    let ext = e.ext();
    if e.is_dir || ext.is_empty() || OWN_ICON.contains(&ext.as_str()) {
        e.path.to_string_lossy().to_lowercase()
    } else {
        format!(".{ext}")
    }
}

impl Model {
    fn new(start: PathBuf) -> crow_render::Result<Self> {
        let mut m = Self::empty()?;
        // Those of other PCs come later: one that is off would keep the window waiting.
        m.drives = files::drives_here();
        m.build_sidebar();
        m.open_dir(start, false);
        Ok(m)
    }

    /// The desktop, whose folder is read when its place is known ([`Model::lay_desk`]). What
    /// nothing is seen of (the drives, for "Send to") comes later.
    fn of_desktop(start: PathBuf, over_wallpaper: bool) -> crow_render::Result<Self> {
        let mut m = Self::empty()?;
        m.cwd = start;
        m.desktop = true;
        m.over_wallpaper = over_wallpaper;
        let s = crow_config::Settings::load();
        m.icons_off = !s.desktop_icons;
        m.desk.auto = s.desktop_auto_arrange;
        m.mode = ViewMode::Medium;
        Ok(m)
    }

    fn empty() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            side: r.text_style(FONT, 12.5, N, Align::Leading)?,
            side_head: r.text_style(FONT, 11.0, S, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            star: r.text_style(FONT_ICONS, 11.5, N, Align::Center)?,
            crumb: r.text_style(FONT, 12.5, N, Align::Leading)?,
            search: r.text_style(FONT, 12.5, N, Align::Leading)?,
            col: r.text_style(FONT, 11.5, S, Align::Leading)?,
            col_r: r.text_style(FONT, 11.5, S, Align::Trailing)?,
            cell: r.text_style(FONT, 12.5, N, Align::Leading)?,
            cell_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
            status: r.text_style(FONT, 11.5, N, Align::Leading)?,
            empty: r.text_style(FONT, 13.0, N, Align::Center)?,
            tile: r.text_style(FONT, 11.5, N, Align::Center)?,
            desk: r
                .text_style("Segoe UI", 12.0, N, Align::Center)?
                .wrapped()?,
            said: r.text_style(FONT, 12.5, N, Align::Leading)?.wrapped()?,
            desk_edit: r
                .text_style("Segoe UI", 12.0, N, Align::Leading)?
                .untrimmed()?,
        };
        let pst = preview::Styles::new(&r)?;
        let options = Options::load();
        Ok(Self {
            renderer: r,
            st,
            sidebar: Vec::new(),
            drives: Vec::new(),
            offline: Vec::new(),
            cwd: PathBuf::new(),
            back: Vec::new(),
            forward: Vec::new(),
            entries: Stamped::default(),
            error: None,
            gone: false,
            view: Stamped::default(),
            sorted: None,
            query: String::new(),
            sort: Sort::Name,
            descending: false,
            selected: None,
            hover: None,
            scroll: 0.0,
            icons: HashMap::new(),
            types: HashMap::new(),
            icon_px: 0,
            opaque: false,
            note: None,
            path_edit: None,
            typed: Default::default(),
            mode: options.view,
            thumbs: HashMap::new(),
            thumb_looks: HashMap::new(),
            pending: HashSet::new(),
            thumb_px: 0,
            analysis: None,
            disk_mode: false,
            bar_held: None,
            searching: false,
            closed: Vec::new(),
            tabs: vec![TabState::new(PathBuf::new(), options.view)],
            active: 0,
            preview_on: false,
            preview: None,
            pst,
            marked: Stamped::default(),
            marked_sum: Cell::default(),
            anchor: None,
            band: None,
            cut: HashSet::new(),
            rename: None,
            rename_at: Default::default(),
            trail: Default::default(),
            before_recent: None,
            undo: Vec::new(),
            redo: Vec::new(),
            drop_hover: None,
            recycled_from: HashMap::new(),
            recycle_bytes: None,
            recent_links: HashMap::new(),
            deep: None,
            pins: pins::load(),
            side_scroll: 0.0,
            tree: Default::default(),
            desktop: false,
            wall: None,
            over_wallpaper: false,
            desk: desk::Desk::new(),
            icons_off: false,
            arrow: (0, None),
            desk_area: Rect::new(0.0, 0.0, 0.0, 0.0),
            show_hidden: crow_config::Settings::load().files_show_hidden,
            pick: None,
            options,
            facts: facts::Facts::new(),
            fields: fields::Fields::default(),
            tops: Vec::new(),
            heads: Vec::new(),
            height: 0.0,
            into_view: false,
            space: RefCell::default(),
            jump: None,
            unkept: false,
            kept_icons: HashMap::new(),
            recheck: Vec::new(),
            icons_new: false,
            archive: None,
            reading: None,
            unreadable: None,
            look_inside: None,
            phones: Vec::new(),
            phone_wanted: None,
            place: Default::default(),
            phone: None,
        })
    }

    fn build_sidebar(&mut self) {
        let mut s = vec![SideLine::Header("Places")];
        let known = [
            ('\u{E80F}', "Home", Known::Profile),
            ('\u{E8FC}', "Desktop", Known::Desktop),
            ('\u{E896}', "Downloads", Known::Downloads),
            ('\u{E8A5}', "Documents", Known::Documents),
            ('\u{EB9F}', "Pictures", Known::Pictures),
            ('\u{EC4F}', "Music", Known::Music),
            ('\u{E714}', "Videos", Known::Videos),
        ];
        for (glyph, label, k) in known {
            if let Some(p) = files::known_folder(k) {
                s.push(SideLine::Place(Place {
                    glyph,
                    label: label.into(),
                    path: p.into(),
                    space: None,
                    twig: None,
                    hidden: false,
                }));
            }
        }
        s.insert(
            s.len().min(2),
            SideLine::Place(Place {
                glyph: '\u{E81C}',
                label: "Recent".into(),
                path: RECENT.into(),
                space: None,
                twig: None,
                hidden: false,
            }),
        );
        s.push(SideLine::Place(Place {
            glyph: '\u{E74D}',
            label: "Recycle Bin".into(),
            path: RECYCLE_BIN.into(),
            space: None,
            twig: None,
            hidden: false,
        }));
        if !self.pins.is_empty() {
            s.push(SideLine::Header("Pinned"));
            for p in &self.pins {
                s.push(SideLine::Place(Place {
                    glyph: '\u{E718}',
                    label: folder_label(p),
                    path: p.clone(),
                    space: None,
                    twig: None,
                    hidden: false,
                }));
            }
        }
        let groups = groups::load();
        if !groups.is_empty() {
            s.push(SideLine::Header("Groups"));
            for g in groups {
                s.push(SideLine::Place(Place {
                    glyph: '\u{E8F1}',
                    path: g.place(),
                    label: g.name,
                    space: None,
                    twig: None,
                    hidden: false,
                }));
            }
        }
        s.push(SideLine::Header(HEAD_PC));
        for d in &self.drives {
            if self.options.hide_empty && d.total.is_none() {
                continue;
            }
            let letter = d.root.trim_end_matches('\\').to_string();
            let label = if d.label.is_empty() {
                format!("Local Disk ({letter})")
            } else {
                format!("{} ({letter})", d.label)
            };
            s.push(SideLine::Place(Place {
                glyph: '\u{EDA2}',
                label,
                path: PathBuf::from(&d.root),
                space: d.free.zip(d.total),
                twig: None,
                hidden: false,
            }));
        }
        for p in &self.phones {
            s.push(SideLine::Place(Place {
                glyph: '\u{E8EA}',
                label: p.clone(),
                path: phone::place(p),
                space: None,
                twig: None,
                hidden: false,
            }));
        }
        for d in &self.offline {
            let name = d.folder.rsplit('\\').next().unwrap_or(&d.folder);
            s.push(SideLine::Place(Place {
                glyph: '\u{E8CE}',
                label: format!("{name} ({}) not connected", d.letter),
                path: PathBuf::from(format!("{}\\", d.letter)),
                space: None,
                twig: None,
                hidden: false,
            }));
        }
        if self.options.tree && !self.desktop {
            s = self.with_tree(s);
        }
        self.sidebar = s;
        self.side_scroll = 0.0;
    }

    /// The sidebar as a tree: its places open to show the folders in them.
    fn with_tree(&self, lines: Vec<SideLine>) -> Vec<SideLine> {
        let mut out = Vec::with_capacity(lines.len());
        let mut section = "";
        for line in lines {
            let mut p = match line {
                SideLine::Header(h) => {
                    section = h;
                    out.push(line);
                    continue;
                }
                SideLine::Place(p) => p,
            };
            let node = tree::Node::top(section, &p.path);
            // (Without looking at the disk: one far away may keep the window waiting.)
            let at = &p.path;
            let opens = !(is_recycle_bin(at) || is_recent(at) || is_options(at))
                && !pc::holds_places(at)
                && groups::name_of(at).is_none()
                && !phone::is_phone(at)
                && !at.ancestors().any(archive::is_archive)
                && self.offline_at(at).is_none();
            let more = if opens { None } else { Some(false) };
            p.twig = Some(self.twig(node.clone(), 0, more));
            out.push(SideLine::Place(p));
            if opens {
                self.grow(&mut out, &node, 1);
            }
        }
        out
    }

    /// The folder of line `i` of the sidebar.
    fn place_path(&self, i: usize) -> Option<&PathBuf> {
        match self.sidebar.get(i)? {
            SideLine::Place(p) => Some(&p.path),
            SideLine::Header(_) => None,
        }
    }

    /// Drives came or went. Says whether the folder shown was on one that is gone.
    fn set_drives(&mut self, drives: Vec<files::Drive>) -> bool {
        let before = core::mem::replace(&mut self.drives, drives);
        if before == self.drives {
            return false;
        }
        let scroll = self.side_scroll;
        self.build_sidebar();
        self.side_scroll = scroll;
        self.hover = None;
        let gone = |root: &str| !self.drives.iter().any(|d| d.root == root);
        before
            .iter()
            .any(|d| gone(&d.root) && self.cwd.starts_with(&d.root))
    }

    /// Phones came or went.
    fn set_phones(&mut self, phones: Vec<String>) {
        // Other apps want files on a disk.
        if phones != self.phones && self.pick.is_none() {
            self.phones = phones;
            let scroll = self.side_scroll;
            self.build_sidebar();
            self.side_scroll = scroll;
            self.hover = None;
        }
    }

    fn on_phone(&self) -> bool {
        phone::is_phone(&self.cwd)
    }

    /// What is shown is not on a disk: files have to be taken out of it first.
    fn elsewhere(&self) -> bool {
        self.on_phone() || self.archive_shown().is_some()
    }

    /// Reads everything again, also what is only read when one asks for it.
    fn refresh(&mut self) {
        self.tree.again();
        match self.on_phone() || pc::is_server(&self.cwd) {
            true => self.open_dir(self.cwd.clone(), false),
            false => self.reload(),
        }
    }

    /// What was read of a phone.
    fn hear_phone(&mut self) {
        let Some(r) = &self.phone else { return };
        let here = r.dir == self.cwd;
        let mut done = None;
        for m in r.rx.try_iter() {
            match m {
                phone::Msg::Found(v) if here => self.entries.extend(v),
                phone::Msg::Found(_) => {}
                phone::Msg::Done(r) => done = Some(r),
            }
        }
        if let Some(r) = done {
            self.phone = None;
            if let (Err(e), true) = (r, here) {
                self.error = Some(match pc::is_server(&self.cwd) {
                    true => format!("{} doesn't say what it shares: {e}", self.cwd.display()),
                    false => format!("Can't read it: {e}. Is it unlocked?"),
                });
            }
        }
        if here {
            let keep = self.selected_entry().map(|e| e.path.clone());
            self.refresh_view();
            self.selected =
                keep.and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
        }
    }

    /// Network drives that are not connected.
    fn set_offline(&mut self, offline: Vec<netdrives::Drive>) {
        if offline != self.offline {
            self.offline = offline;
            let scroll = self.side_scroll;
            self.build_sidebar();
            self.side_scroll = scroll;
            self.hover = None;
        }
    }

    /// The one that is this place in the sidebar.
    fn offline_at(&self, p: &Path) -> Option<&netdrives::Drive> {
        let letter = drive_letter(p)?;
        let mut all = self.offline.iter();
        all.find(|d| d.letter.starts_with(letter))
    }

    fn in_recycle_bin(&self) -> bool {
        is_recycle_bin(&self.cwd)
    }

    fn in_recent(&self) -> bool {
        is_recent(&self.cwd)
    }

    /// What is in all folders of a group.
    fn read_group(name: &str, hidden: bool) -> std::io::Result<Vec<Entry>> {
        let all = groups::load();
        let g = all.iter().find(|g| g.name == name);
        let g = g.ok_or_else(|| std::io::Error::other("This group is no more"))?;
        let read = |p: &PathBuf| listing::read(p, hidden).unwrap_or_default();
        Ok(g.folders.iter().flat_map(read).collect())
    }

    /// The archive that is shown, as a folder.
    fn archive_shown(&self) -> Option<&Path> {
        let here = |f: &&Path| self.cwd.starts_with(f);
        let read = self.archive.as_ref().map(|a| a.file.as_path());
        let reading = self.reading.as_ref().map(|r| r.0.as_path());
        read.filter(here).or(reading.filter(here))
    }

    /// The one things can be added to and taken out of.
    fn archive_changes(&self) -> bool {
        self.archive_shown().is_some_and(archive::can_change)
    }

    /// What is in a folder of an archive.
    fn read_archive(&mut self, file: PathBuf, inner: &str) -> std::io::Result<Vec<Entry>> {
        if let Some((f, why)) = &self.unreadable
            && *f == file
        {
            return Err(std::io::Error::other(why.clone()));
        }
        let known = |a: &archive::Index| a.file == file && a.current();
        if !self.archive.as_ref().is_some_and(known) {
            self.archive = None;
            // Also when nobody is there to wait for it.
            if !archive::Index::quick(&file) && WINDOW.load(Relaxed) {
                if self.reading.as_ref().is_none_or(|r| r.0 != file) {
                    self.reading = Some((file, false));
                }
                return Ok(Vec::new());
            }
            let index = archive::Index::read(&file);
            self.archive = Some(index.map_err(|e| std::io::Error::other(e.words()))?);
        }
        self.reading = None;
        let list = self.archive.as_ref().and_then(|a| a.list(inner));
        list.ok_or_else(|| std::io::Error::other("The archive has no such folder"))
    }

    /// Looks for names in the archive that is shown.
    fn search_archive(&mut self) {
        let Some((_, inner)) = archive::split(&self.cwd) else {
            return;
        };
        let Some(a) = &self.archive else { return };
        let query = self.query.trim().to_string();
        let found = a.find(&inner, &query::Query::new(&query), deep::MAX_RESULTS);
        let mut d = deep::Search::finished(self.cwd.clone(), query, std::sync::mpsc::channel().1);
        d.capped = found.len() >= deep::MAX_RESULTS;
        *self.entries = found;
        self.deep = Some(d);
        self.scroll = 0.0;
        self.marked.clear();
        self.refresh_view();
    }

    /// Reads `dir` and shows it; `record` pushes the current folder on the back stack.
    fn open_dir(&mut self, dir: PathBuf, record: bool) {
        self.remember_place();
        self.gone = false;
        self.deep = None; // stops a search of the previous folder
        (self.phone, self.phone_wanted) = (None, None);
        // Recent's order is its own.
        if !is_recent(&dir)
            && let Some(before) = self.before_recent.take()
        {
            (self.sort, self.descending) = before;
        }
        if self.analysis.as_ref().is_some_and(|a| a.root() != dir) {
            self.analysis = None;
        }
        let read = if is_recycle_bin(&dir) {
            self.open_place(&dir)
        } else if self.desktop {
            desktop::read(&dir, self.desk.special())
        } else if is_options(&dir) {
            Ok(Vec::new())
        } else if let Some(name) = groups::name_of(&dir) {
            Self::read_group(name, self.show_hidden)
        } else if is_recent(&dir) {
            // Newest first, the way Recent is meant to be read.
            let before = (self.sort, self.descending);
            self.before_recent.get_or_insert(before);
            self.sort = Sort::Modified;
            self.descending = true;
            self.open_place(&dir)
        } else if dir.as_os_str() == phone::ROOT {
            Ok(phone::devices())
        } else if phone::is_phone(&dir) || pc::is_server(&dir) {
            self.phone_wanted = Some(dir.clone());
            Ok(Vec::new())
        } else if pc::is_this_pc(&dir) {
            Ok(self.read_this_pc())
        } else if let Some((file, inner)) = archive::split(&dir) {
            self.read_archive(file, &inner)
        } else if self.reads_far(&dir) {
            (self.archive, self.reading) = (None, None);
            self.open_place(&dir)
        } else {
            (self.archive, self.reading) = (None, None);
            listing::read(&dir, self.show_hidden)
        };
        match read {
            Ok(entries) => {
                if record && !self.cwd.as_os_str().is_empty() && self.cwd != dir {
                    self.back.push(core::mem::take(&mut self.cwd));
                    self.forward.clear();
                }
                if !places::is_one(&dir) && !self.reads_far(&dir) {
                    self.place = Default::default();
                }
                self.cwd = dir;
                *self.entries = entries;
                self.error = None;
                self.take_look();
                if let Some(p) = &mut self.pick {
                    p.sure = None;
                    p.selected(Some(&self.cwd));
                }
            }
            Err(e) => {
                if self.cwd.as_os_str().is_empty() {
                    self.cwd = dir;
                    self.entries.clear();
                }
                let what = match archive::inside(&self.cwd) || opens_here(&self.cwd) {
                    true => "archive",
                    false => "folder",
                };
                self.error = Some(format!("Can't open this {what}: {e}"));
            }
        }
        self.query.clear();
        self.searching = false;
        self.jump = None;
        self.selected = None;
        self.marked.clear();
        self.anchor = None;
        self.rename = None;
        self.scroll = 0.0;
        self.note = None;
        self.thumbs.clear();
        self.pending.clear();
        self.facts.forget();
        self.refresh_view();
    }

    /// Creates "New folder" (or "New folder (2)", ...) here and selects it.
    fn new_folder(&mut self) {
        if is_virtual(&self.cwd) {
            return;
        }
        let mut n = 1;
        let path = loop {
            let name = if n == 1 {
                "New folder".to_string()
            } else {
                format!("New folder ({n})")
            };
            let p = self.cwd.join(&name);
            if !p.exists() {
                break p;
            }
            n += 1;
        };
        match std::fs::create_dir(&path) {
            Ok(()) => {
                self.show_new(&path);
                self.undo.push(fileops::Undo::Created(path.clone()));
                // Ready to be named, as in Explorer.
                self.rename = Some(self.renaming(path, true));
            }
            Err(e) => self.note = Some((format!("Can't create a folder here: {e}"), true)),
        }
    }

    /// Makes a document of a kind here, ready to be named.
    fn new_document(&mut self, t: &sendto::Template) {
        if is_virtual(&self.cwd) {
            return;
        }
        match t.make(&self.cwd) {
            Ok(path) => {
                self.show_new(&path);
                self.undo.push(fileops::Undo::Created(path.clone()));
                self.rename = Some(self.renaming(path, false));
            }
            Err(e) => self.note = Some((format!("Can't create a file here: {e}"), true)),
        }
    }

    /// Creates "New Text Document.txt" (or "... (2).txt") here, ready to be named.
    fn new_text_document(&mut self) {
        if is_virtual(&self.cwd) {
            return;
        }
        let path = fileops::unique(&self.cwd, "New Text Document", "txt");
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                self.show_new(&path);
                self.undo.push(fileops::Undo::Created(path.clone()));
                self.rename = Some(self.renaming(path, false));
            }
            Err(e) => self.note = Some((format!("Can't create a file here: {e}"), true)),
        }
    }

    /// What was just made here, selected: seen also where a filter is typed that it doesn't
    /// fit, since it is to be named.
    fn show_new(&mut self, path: &Path) {
        self.reload();
        self.marked.clear();
        self.select_path(path);
        // (Far away, when it is read: `places`.)
        if self.selected.is_none() && self.place.select.is_none() && !self.query.is_empty() {
            self.query.clear();
            self.refresh_view();
            self.select_path(path);
        }
    }

    /// An item whose name is about to be changed in place.
    fn renaming(&self, path: PathBuf, is_dir: bool) -> rename::Rename {
        let name = fileops::file_name(&path);
        let shown = match self.desktop {
            true => self.desk.names.get(&path).cloned(),
            false => {
                let e = self.entries.iter().find(|e| e.path == path);
                e.map(|e| self.shown_name(e).to_string())
            }
        };
        let shown = shown.unwrap_or_else(|| name.clone());
        rename::Rename::shown_as(path, name, &shown, is_dir)
    }

    /// Desktop mode: the box a name is being changed in.
    fn rename_box(&self) -> Option<rename::EditBox> {
        let r = self.rename.as_ref()?;
        let k = self.renamed_at()?;
        let cell = *self.desk.cells.get(k)?;
        let (icon, label) = self.desk.parts(cell);
        let (x, y) = (icon.x + icon.w / 2.0, icon.y + icon.h / 2.0);
        let screens = &self.desk.screens;
        let screen = screens.iter().find(|s| s.contains(x, y)).copied();
        Some(rename::EditBox::new(
            &r.edit,
            label,
            screen.unwrap_or(self.desk_area),
            self.desk_line(),
            &|s| self.measure_name(s),
        ))
    }

    /// Height of a line of the desktop's names.
    fn desk_line(&self) -> f32 {
        let h = self
            .renderer
            .measure_height(&utf16("Ag"), &self.st.desk, 100.0);
        h.ceil()
    }

    fn measure_name(&self, s: &str) -> f32 {
        self.renderer.measure(&utf16(s), &self.st.desk_edit)
    }

    /// Puts the caret of the name being changed at a point; `extend` selects up to there.
    /// False when there is none.
    fn rename_caret(&mut self, (x, y): (f32, f32), extend: bool) -> bool {
        if !self.desktop {
            let at = self.name_caret_at(x);
            let r = self.rename.as_mut();
            return r.map(|r| r.edit.go(at, extend)).is_some();
        }
        let (Some(b), Some(r)) = (self.rename_box(), &self.rename) else {
            return false;
        };
        let at = b.at(x, y, &r.edit.text, &|s| self.measure_name(s));
        if let Some(r) = &mut self.rename {
            r.edit.go(at, extend);
        }
        true
    }

    /// Moves the caret of the name being changed on the desktop a line up or down.
    fn rename_step(&mut self, by: isize, extend: bool) {
        let (Some(b), Some(r)) = (self.rename_box(), &self.rename) else {
            return;
        };
        let at = b.step(r.edit.caret, by, &r.edit.text, &|s| self.measure_name(s));
        if let Some(r) = &mut self.rename {
            r.edit.go(at, extend);
        }
    }

    /// Shows or hides hidden items here and saves the choice for every Files window.
    fn toggle_hidden(&mut self) {
        let mut s = crow_config::Settings::load();
        s.files_show_hidden = !self.show_hidden;
        self.show_hidden = s.files_show_hidden;
        self.tree.again();
        let saved = s.save();
        self.reload();
        self.note = Some(match saved {
            Ok(()) if self.show_hidden => ("Hidden items are shown (dimmed)".into(), false),
            Ok(()) => ("Hidden items are hidden".into(), false),
            Err(e) => (format!("Couldn't save the choice: {e}"), true),
        });
    }

    fn is_pinned(&self, p: &Path) -> bool {
        self.pins.iter().any(|q| pins::same(q, p))
    }

    /// Pins a folder to the sidebar, or unpins it; saves the list.
    fn set_pinned(&mut self, p: &Path, pin: bool) {
        if pin {
            if self.is_pinned(p) {
                return;
            }
            if self.pins.len() >= pins::MAX {
                self.note = Some((
                    format!("The sidebar holds {} pins at most", pins::MAX),
                    true,
                ));
                return;
            }
            self.pins.push(p.to_path_buf());
        } else {
            self.pins.retain(|q| !pins::same(q, p));
        }
        self.build_sidebar();
        self.note = Some(match pins::save(&self.pins) {
            Ok(()) if pin => (format!("Pinned {} to the sidebar", folder_label(p)), false),
            Ok(()) => (format!("Unpinned {}", folder_label(p)), false),
            Err(e) => (format!("Couldn't save the pins: {e}"), true),
        });
    }

    /// Selects an entry and scrolls it into view.
    fn select_path(&mut self, path: &Path) {
        self.selected = self.view.iter().position(|&i| self.entries[i].path == path);
        self.into_view = true;
        // A folder far away is read again on a thread: what was just renamed or made in it is
        // selected once that is done.
        if self.selected.is_none() && self.place.is_read() {
            self.place.select = Some(path.to_path_buf());
        }
    }

    /// Opens `dir` and selects `path` in it (from the disk usage view).
    fn reveal(&mut self, dir: PathBuf, path: &Path) {
        self.analysis = None;
        self.disk_mode = false;
        self.open_dir(dir, true);
        self.select_path(path);
    }

    /// Another view of the folder, for the ones opened after it too.
    fn set_view(&mut self, v: ViewMode) {
        if self.desktop || v == self.mode {
            return;
        }
        self.mode = v;
        if self.options.own_views {
            self.keep_look();
        } else {
            self.options.view = v;
        }
        self.save_options();
        self.into_view = true;
    }

    /// Keeps how folders are shown, and shows this one so.
    fn save_options(&mut self) {
        if let Err(e) = self.options.save() {
            self.note = Some((format!("Couldn't save the choice: {e}"), true));
        }
        self.preview = None;
        // Other pictures, and other drives.
        self.thumbs.clear();
        self.pending.clear();
        let scroll = self.side_scroll;
        self.build_sidebar();
        self.side_scroll = scroll;
        let keep = self.selected_entry().map(|e| e.path.clone());
        self.refresh_view();
        self.selected =
            keep.and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
    }

    /// Turns one of the Folder options on or off.
    fn flip(&mut self, i: usize) {
        if i == options::SWITCHES.len() {
            return self.toggle_hidden();
        }
        let tree = (self.options.tree, self.options.expand_open);
        if let Some(b) = self.options.switch(i) {
            *b = !*b;
            self.save_options();
        }
        if tree != (self.options.tree, self.options.expand_open) {
            self.tree.unfollow();
            self.tree.keys &= self.options.tree;
            self.residebar();
        }
    }

    /// A letter was typed: to the file of that name.
    fn jump_by(&mut self, c: char) {
        const PAUSE: std::time::Duration = std::time::Duration::from_millis(900);
        let mut typed = match self.jump.take() {
            Some((t, at)) if at.elapsed() < PAUSE => t,
            _ => String::new(),
        };
        // The same letter again goes to the next one.
        let again = typed.chars().eq([c]);
        if !again {
            typed.push(c);
        }
        let from = match self.selected {
            Some(k) if again || typed.chars().count() == 1 => k + 1,
            Some(k) => k,
            None => 0,
        };
        if let Some(k) = self.find_name(&typed, from) {
            self.select_only(k);
            self.into_view = true;
        }
        self.jump = Some((typed, std::time::Instant::now()));
    }

    fn reload(&mut self) {
        // A folder made or renamed here is in the tree too.
        self.tree.fresh(&self.cwd);
        if self.deep.is_some() {
            return; // the entries are search results, not the folder's listing
        }
        if self.on_phone() || pc::is_server(&self.cwd) {
            return; // it takes too long to do it unasked
        }
        let read = if places::is_one(&self.cwd) || self.reads_far(&self.cwd) {
            match self.read_place_again() {
                Some(read) => read,
                None => return, // it is being read
            }
        } else if is_options(&self.cwd) {
            Ok(Vec::new())
        } else if self.in_this_pc() {
            Ok(self.read_this_pc())
        } else if let Some(name) = groups::name_of(&self.cwd) {
            Self::read_group(name, self.show_hidden)
        } else if self.desktop {
            desktop::read(&self.cwd, self.desk.special())
        } else if let Some((file, inner)) = archive::split(&self.cwd) {
            self.read_archive(file, &inner)
        } else {
            listing::read(&self.cwd, self.show_hidden)
        };
        self.relist(read);
    }

    /// A folder's own icon comes with a `desktop.ini` in it, which Windows reads only while
    /// the folder is read-only: when a folder changed so, its icon is asked for again.
    fn forget_folder_icons(&mut self, now: &[Entry]) {
        let changed = now.iter().filter(|e| e.is_dir).filter(|e| {
            let before = self.entries.iter().find(|b| b.path == e.path);
            before.is_some_and(|b| b.attrs != e.attrs || b.modified != e.modified)
        });
        for e in changed {
            self.icons.remove(&icon_key(e));
        }
    }

    /// What is in the folder now.
    fn relist(&mut self, read: std::io::Result<Vec<Entry>>) {
        let mut keep = self.selected_entry().map(|e| e.path.clone());
        let mut anchor = self.anchor.and_then(|k| self.path_at(k).cloned());
        self.gone = matches!(&read, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if let Ok(entries) = read {
            // What another program renamed is still what is selected, as in Explorer.
            let now = |p| listing::renamed(&self.entries, &entries, p);
            (keep, anchor) = (keep.map(now), anchor.map(now));
            // Their order is known, if they are the same.
            if *self.entries != entries {
                self.forget_folder_icons(&entries);
                *self.entries = entries;
            }
            self.error = None;
        }
        self.refresh_view();
        self.selected =
            keep.and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
        self.anchor =
            anchor.and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
        if !self.marked.is_empty() {
            let present: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
            self.marked.retain(|p| present.contains(p));
        }
        // Far away they are not looked at: pasting says it.
        self.cut.retain(|p| places::is_far(p) || p.exists());
        let gone = |r: &rename::Rename| self.entries.iter().all(|e| e.path != r.path);
        if self.rename.as_ref().is_some_and(gone) {
            self.rename = None;
        }
    }

    /// The folder shown was deleted, or renamed, while it was shown: the nearest one above it
    /// that is there is shown instead, as in Explorer.
    fn leave_if_gone(&mut self) {
        if !std::mem::take(&mut self.gone) || self.desktop || is_virtual(&self.cwd) {
            return;
        }
        let Some(up) = self.cwd.ancestors().skip(1).find(|p| p.is_dir()) else {
            return;
        };
        let what = fileops::file_name(&self.cwd);
        self.open_dir(up.to_path_buf(), false);
        self.note = Some((
            format!("\u{201C}{what}\u{201D} isn't there any more"),
            false,
        ));
    }

    // --- selection --------------------------------------------------------------------------

    fn path_at(&self, k: usize) -> Option<&PathBuf> {
        self.view.get(k).map(|&i| &self.entries[i].path)
    }

    fn is_sel(&self, k: usize) -> bool {
        if self.marked.is_empty() {
            self.selected == Some(k)
        } else {
            self.path_at(k).is_some_and(|p| self.marked.contains(p))
        }
    }

    /// The selected entries' paths, in the order shown.
    fn selection(&self) -> Vec<PathBuf> {
        // Nor are drives, and what other computers share.
        if pc::holds_places(&self.cwd) {
            return Vec::new();
        }
        (0..self.view.len())
            .filter(|&k| self.is_sel(k))
            .filter_map(|k| self.path_at(k).cloned())
            // The Recycle Bin and the like are not files to copy or delete.
            .filter(|p| !desk::is_special(p))
            .collect()
    }

    fn select_only(&mut self, k: usize) {
        // The status bar is about what is selected again.
        self.note = None;
        self.marked.clear();
        self.selected = Some(k);
        self.anchor = Some(k);
    }

    /// Ctrl+click: adds or removes one entry.
    fn toggle(&mut self, k: usize) {
        let Some(p) = self.path_at(k).cloned() else {
            return;
        };
        if self.marked.is_empty()
            && let Some(f) = self.selected.and_then(|f| self.path_at(f).cloned())
        {
            self.marked.insert(f);
        }
        if self.marked.remove(&p) {
            if self.selected == Some(k) {
                self.selected = None;
            }
        } else {
            self.marked.insert(p);
            self.selected = Some(k);
        }
        self.anchor = Some(k);
    }

    /// Shift+click: everything from the anchor to `k`.
    fn extend_to(&mut self, k: usize) {
        let a = self.anchor.or(self.selected).unwrap_or(k);
        self.anchor = Some(a);
        self.note = None;
        let (lo, hi) = (a.min(k), a.max(k));
        *self.marked = (lo..=hi).filter_map(|i| self.path_at(i).cloned()).collect();
        self.selected = Some(k);
    }

    /// How many of the marked are shown, and how big they are. (Each frame says so.)
    fn marked_sum(&self) -> (usize, u64) {
        let stamps = [self.marked.stamp(), self.view.stamp(), self.entries.stamp()];
        let (known, sum) = self.marked_sum.get();
        if known == stamps {
            return sum;
        }
        let shown = self.view.iter().map(|&i| &self.entries[i]);
        let sum = shown
            .filter(|e| self.marked.contains(&e.path))
            .fold((0, 0), |(n, b), e| (n + 1, b + e.size.unwrap_or(0)));
        self.marked_sum.set((stamps, sum));
        sum
    }

    fn select_all(&mut self) {
        *self.marked = (0..self.view.len())
            .filter_map(|i| self.path_at(i).cloned())
            .collect();
        if self.selected.is_none() && !self.view.is_empty() {
            self.selected = Some(0);
        }
    }

    fn select_none(&mut self) {
        self.selected = None;
        self.marked.clear();
    }

    /// Everything that isn't selected is, and the other way around.
    fn invert_selection(&mut self) {
        let n = self.view.len();
        let others: Vec<usize> = (0..n).filter(|&k| !self.is_sel(k)).collect();
        let paths = others.iter().filter_map(|&k| self.path_at(k).cloned());
        *self.marked = paths.collect();
        self.selected = others.first().copied();
        self.anchor = self.selected;
        self.note = None;
    }

    fn type_text(&self, e: &Entry) -> String {
        if self.in_recycle_bin() {
            return self.recycled_from.get(&e.path).cloned().unwrap_or_default();
        }
        if let Some(d) = &self.deep {
            // Where under the searched folder, which is what tells same-named results apart.
            let parent = e.path.parent().unwrap_or(&e.path);
            return match parent.strip_prefix(&d.root) {
                Ok(rel) if rel.as_os_str().is_empty() => "(this folder)".into(),
                Ok(rel) => rel.to_string_lossy().replace('/', "\\"),
                Err(_) => parent.display().to_string(),
            };
        }
        if self.in_recent() {
            return e
                .path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
        }
        if self.in_this_pc() {
            return self.drive_text(e);
        }
        if e.is_dir {
            return "File folder".into();
        }
        let ext = e.ext();
        self.types.get(&ext).cloned().unwrap_or_else(|| {
            if ext.is_empty() {
                "File".into()
            } else {
                format!("{} File", ext.to_uppercase())
            }
        })
    }

    /// The paths shown, in the order of the view.
    fn shown_paths(&self) -> Vec<PathBuf> {
        let paths = self.view.iter().map(|&i| self.entries[i].path.clone());
        paths.collect()
    }

    /// Desktop mode: the window covers `area`; the icons go on the displays' work areas.
    fn lay_desk(
        &mut self,
        area: crow_win32::PxRect,
        displays: &[(crow_win32::monitor::MonitorRects, bool)],
        d: u32,
    ) {
        let dips = |px: i32| dpi::to_dips(px, d);
        let rect = |r: crow_win32::PxRect| {
            Rect::new(
                dips(r.left - area.left),
                dips(r.top - area.top),
                dips(r.width()),
                dips(r.height()),
            )
        };
        self.desk_area = rect(area);
        self.desk.screens = displays.iter().map(|(m, _)| rect(m.work)).collect();
        self.desk.load(dips(1000) / 1000.0);
        self.load_icons(d);
        if self.desk.arrow.is_none() {
            let px = dpi::to_px(self.desk.icon, d) as u32;
            self.desk.arrow = crow_win32::icon::shortcut_arrow(px)
                .and_then(|i| self.renderer.image_from_icon(&i).ok());
        }
        self.reload();
    }

    /// Desktop mode: the icons and their names, as they were the last time, to be there at
    /// once. All of them are read again after that.
    fn load_icons(&mut self, d: u32) {
        let px = dpi::to_px(self.desk.icon, d).max(32) as u32;
        if self.thumb_px == px {
            return;
        }
        self.thumbs.clear();
        self.pending.clear();
        self.thumb_px = px;
        let mut looks = Vec::new();
        let sheet = kept::Sheet::open_with(KEPT_ICONS, &px.to_string(), |data| {
            looks.push(look_of(Some(data)));
        });
        let Some(sheet) = sheet else { return };
        for (n, (i, look)) in sheet.items().iter().zip(looks).enumerate() {
            let Some(img) = Image::from_kept(&sheet, n, dpi::BASE_DPI as f32) else {
                continue;
            };
            if i.name == KEPT_ARROW {
                self.desk.arrow = Some(img);
                continue;
            }
            let path = PathBuf::from(&i.name);
            self.desk.names.entry(path).or_insert(i.note.clone());
            self.thumb_looks.insert(i.name.clone(), look);
            self.thumbs.insert(i.name.clone(), Some(img));
        }
    }

    /// Desktop mode: the icons were drawn. Windows keeps what was, so that the next time one
    /// or two of them are, and the others need not be ready for it.
    fn put_icons_away(&self) {
        let icons = self.thumbs.values().flatten();
        for img in icons.chain(self.desk.arrow.as_ref()) {
            img.release();
        }
    }

    /// Desktop mode: keeps the icons for the next start.
    fn keep_icons(&mut self) {
        self.unkept = false;
        let item = |name: String, note: &str, img: &Image| {
            let p = img.pixels()?;
            Some(kept::Item {
                name,
                note: note.to_string(),
                width: p.width,
                height: p.height,
                data: p.data,
            })
        };
        let mut all: Vec<kept::Item> = self
            .entries
            .iter()
            .filter_map(|e| {
                let path = e.path.to_string_lossy().into_owned();
                let img = self.thumbs.get(&path)?.as_ref()?;
                item(path, self.desk.names.get(&e.path)?, img)
            })
            .collect();
        let arrow = self.desk.arrow.as_ref();
        all.extend(arrow.and_then(|a| item(KEPT_ARROW.into(), "", a)));
        let key = self.thumb_px.to_string();
        let keep = move || kept::keep_items(KEPT_ICONS, &key, &all);
        let _ = std::thread::Builder::new().spawn(keep);
    }

    /// Desktop mode: works out where the icons are, and their names.
    fn arrange_desk(&mut self) {
        if !self.desktop {
            return;
        }
        let shown = self.shown_paths();
        self.desk.arrange(&shown.iter().collect::<Vec<_>>());
        for p in shown {
            self.desk.names.entry(p).or_insert_with_key(|p| {
                files::display_name(&p.to_string_lossy()).unwrap_or_else(|| fileops::file_name(p))
            });
        }
    }

    /// Desktop mode: shows the icons or not, and keeps them lined up or not.
    fn set_icons(&mut self, shown: bool, auto: bool) {
        self.icons_off = !shown;
        (self.selected, self.anchor, self.rename) = (None, None, None);
        self.marked.clear();
        self.refresh_view();
        if auto != self.desk.auto {
            self.change_desk(|desk, items| desk.set_auto(auto, items));
        }
    }

    /// Desktop mode: a change of the icons' places.
    fn change_desk(&mut self, f: impl FnOnce(&mut desk::Desk, &[&PathBuf])) {
        let shown = self.shown_paths();
        f(&mut self.desk, &shown.iter().collect::<Vec<_>>());
    }

    /// Desktop mode: selects what the box being drawn touches.
    fn select_in_band(&mut self) {
        let Some(b) = &self.desk.band else { return };
        let r = b.rect();
        let mut marked = b.kept.clone();
        let mut last = None;
        for (k, cell) in self.desk.cells.iter().enumerate() {
            let t = cell.inset(6.0, 4.0);
            let apart = t.x > r.right() || t.right() < r.x || t.y > r.bottom() || t.bottom() < r.y;
            if !apart && let Some(p) = self.path_at(k) {
                marked.insert(p.clone());
                last = Some(k);
            }
        }
        *self.marked = marked;
        self.selected = last;
        self.anchor = last;
    }

    /// Another order or other things of the same folder: what is selected stays so.
    fn view_again(&mut self) {
        let keep = self.selected_entry().map(|e| e.path.clone());
        let anchor = self.anchor.and_then(|k| self.path_at(k).cloned());
        self.refresh_view();
        let mut at = [keep, anchor].map(|p| {
            let p = p?;
            (0..self.view.len()).find(|&k| self.path_at(k) == Some(&p))
        });
        (self.selected, self.anchor) = (at[0].take(), at[1].take());
    }

    fn refresh_view(&mut self) {
        // Type names come from the shell once per extension. The desktop shows none, and is
        // in a hurry.
        let stamp = self.entries.stamp();
        let seen = self.sorted.as_ref().is_some_and(|k| k.0 == stamp) && !self.types.is_empty();
        let typed = !seen && (!self.desktop || self.sort == Sort::Type);
        if typed && self.types.is_empty() {
            let kept = kept::items(KEPT_TYPES, "");
            self.types = kept.into_iter().map(|i| (i.name, i.note)).collect();
        }
        for e in self.entries.iter().filter(|_| typed) {
            let ext = e.ext();
            if !e.is_dir && !self.types.contains_key(&ext) {
                let name = files::type_name(&format!("x.{ext}"), false).unwrap_or_else(|| {
                    if ext.is_empty() {
                        "File".into()
                    } else {
                        format!("{} File", ext.to_uppercase())
                    }
                });
                self.types.insert(ext, name);
            }
        }
        let types = &self.types;
        // Search results already match every word; the filter would match the whole phrase.
        let query = if self.deep.is_some() {
            ""
        } else {
            self.query.as_str()
        };
        let special = self.is_special();
        let order = listing::Order {
            sort: self.sort,
            descending: self.descending,
            folders_first: self.options.folders_first || self.desktop,
            group: if special || !self.mode.rows() {
                options::Group::Off
            } else {
                self.options.group
            },
        };
        // What else it goes by may be another now.
        let passing = self.sort.slow()
            || (self.sort == Sort::Size && self.options.folder_sizes)
            || order.group == options::Group::Changed;
        let known = |k: &(u64, listing::Order, Vec<usize>)| (k.0, k.1) == (stamp, order);
        if passing || !self.sorted.as_ref().is_some_and(known) {
            let facts = &self.facts;
            let all = listing::sorted(&self.entries, &order, |e, column| match column {
                Sort::Type if e.is_dir => "File folder".into(),
                Sort::Type => types.get(&e.ext()).cloned().unwrap_or_default(),
                Sort::Attributes => format!("{:08x}", e.attrs),
                other => facts.get(&e.path, other).unwrap_or_default().into(),
            });
            self.sorted = Some((stamp, order, all));
        }
        let sorted = self.sorted.as_ref().map_or(&[][..], |k| &k.2);
        let mut view = listing::matching(&self.entries, sorted, query);
        if let Some(p) = &self.pick {
            let entries = &self.entries;
            view.retain(|&i| p.shows(&entries[i].name, entries[i].is_dir));
        }
        if self.in_this_pc() && self.sort == Sort::Name {
            // By their letters.
            let entries = &self.entries;
            view.sort_by(|&a, &b| entries[a].path.cmp(&entries[b].path));
            if self.descending {
                view.reverse();
            }
        }
        if self.icons_off {
            view.clear();
        }
        *self.view = view;
        self.lay_out();
        self.arrange_desk();
    }

    /// How high what is below the list is.
    fn foot(&self) -> f32 {
        let strip = match self.pick {
            Some(_) => pick::HEIGHT,
            None if self.options.strip => strip::HEIGHT,
            None => 0.0,
        };
        STATUS_H + strip
    }

    /// Where files are chosen for another app.
    fn pick_area(&self, size: (f32, f32)) -> Rect {
        let x = self.main_x();
        let h = pick::HEIGHT;
        Rect::new(x, size.1 - h, size.0 - x - M, h)
    }

    /// Takes what is selected or typed, for another app.
    fn take_pick(&mut self) {
        let selection = self.selection();
        let cwd = self.cwd.clone();
        let Some(p) = &mut self.pick else { return };
        match p.take(&cwd, &selection) {
            Ok(Some(dir)) => self.open_dir(dir, true),
            Ok(None) => {}
            Err(e) => self.note = Some((e, true)),
        }
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.selected
            .and_then(|k| self.view.get(k))
            .map(|&i| &self.entries[i])
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.remember_place();
            let cur = core::mem::take(&mut self.cwd);
            self.forward.push(cur.clone());
            self.open_dir(p, false);
            self.come_back(&cur);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            self.remember_place();
            let cur = core::mem::take(&mut self.cwd);
            self.back.push(cur.clone());
            self.open_dir(p, false);
            self.come_back(&cur);
        }
    }

    fn go_up(&mut self) {
        if self.in_recent() {
            if let Some(d) = files::known_folder(Known::Profile) {
                self.open_dir(d.into(), true);
            }
            return;
        }
        if is_options(&self.cwd) {
            return self.go_back();
        }
        if self.cwd.as_os_str() == phone::ROOT {
            if let Some(d) = files::known_folder(Known::Profile) {
                self.open_dir(d.into(), true);
            }
            return;
        }
        if groups::name_of(&self.cwd).is_some() {
            if let Some(d) = files::known_folder(Known::Profile) {
                self.open_dir(d.into(), true);
            }
            return;
        }
        if self.in_recycle_bin() {
            // Up from the Recycle Bin is the Desktop, as in Explorer.
            if let Some(d) = files::known_folder(Known::Desktop) {
                self.open_dir(d.into(), true);
            }
            return;
        }
        if pc::holds_places(&self.cwd) {
            return;
        }
        let parent = self.cwd.parent().map(Path::to_path_buf);
        // For another app it has to be a folder.
        let above = || pc::above(&self.cwd).filter(|_| self.pick.is_none());
        if let Some(parent) = parent.or_else(above) {
            self.open_above(parent);
        }
    }

    /// A folder that the one shown is in: that one is selected there.
    fn open_above(&mut self, dir: PathBuf) {
        let from = self.cwd.clone();
        self.open_dir(dir, true);
        if self.cwd != from {
            self.come_back(&from);
        }
    }

    /// Opens the selected entry: folders in place, files with their default app.
    fn activate(&mut self) -> Option<String> {
        let e = self.selected_entry()?.clone();
        if self.in_recycle_bin() {
            return Some(format!(
                "Restore {} to open it (right-click, Restore)",
                e.name
            ));
        }
        if desk::is_special(&e.path) {
            let exe = std::env::current_exe().ok()?.to_string_lossy().into_owned();
            let r = if desk::is_recycle_bin(&e.path) {
                crow_win32::shell::run(&exe, RECYCLE_BIN)
            } else if desk::is_this_pc(&e.path) {
                crow_win32::shell::run(&exe, pc::THIS_PC)
            } else {
                crow_win32::shell::open(&format!("shell:{}", e.path.to_string_lossy()))
            };
            return r
                .err()
                .map(|err| format!("Can't open {}: {}", e.name, err.message()));
        }
        if self.desktop && e.is_dir {
            // The desktop stays the desktop: a folder opens in a Files window.
            let exe = std::env::current_exe().ok()?;
            let dir = e.path.to_string_lossy().into_owned();
            let arg = if dir.ends_with('\\') {
                format!("\"{dir}\\\"")
            } else {
                format!("\"{dir}\"")
            };
            return crow_win32::shell::run(&exe.to_string_lossy(), &arg)
                .err()
                .map(|err| format!("Can't open {}: {}", e.name, err.message()));
        }
        if e.is_dir {
            self.open_dir(e.path, true);
            None
        } else if let Some(dir) = self.folder_behind(&e) {
            self.open_dir(dir, true);
            None
        } else if self.elsewhere() {
            self.look_inside = Some(e.path);
            None
        } else if self.pick.is_some() {
            self.take_pick();
            None
        } else if opens_here(&e.path) && !self.desktop {
            self.unreadable = None;
            self.open_dir(e.path, true);
            None
        } else {
            self.open_file(&e)
        }
    }

    // --- geometry -------------------------------------------------------------------------

    fn main_x(&self) -> f32 {
        SIDEBAR_W + M
    }

    /// Where the disk usage view goes: the column headers and the table together.
    /// Right edge of the list (left of the preview pane when it is open).
    fn content_right(&self, size: (f32, f32)) -> f32 {
        size.0
            - M
            - if self.preview_shown() {
                preview::WIDTH + 12.0
            } else {
                0.0
            }
    }

    fn preview_shown(&self) -> bool {
        self.preview_on && self.analysis.is_none()
    }

    /// What is selected is shown in full somewhere.
    fn looks_closely(&self) -> bool {
        self.preview_shown() || self.options.strip && self.pick.is_none() && !self.desktop
    }

    fn preview_rect(&self, size: (f32, f32)) -> Rect {
        Rect::new(
            size.0 - M - preview::WIDTH,
            COLS_Y,
            preview::WIDTH,
            (size.1 - COLS_Y - self.foot() - 8.0).max(0.0),
        )
    }

    // --- tabs -------------------------------------------------------------------------------

    fn snapshot_tab(&self) -> TabState {
        TabState {
            cwd: self.cwd.clone(),
            back: self.back.clone(),
            forward: self.forward.clone(),
            sort: self.sort,
            descending: self.descending,
            mode: self.mode,
            scroll: self.scroll,
            selected: self.selected_entry().map(|e| e.path.clone()),
            disk_mode: self.disk_mode,
        }
    }

    fn restore_tab(&mut self, t: TabState) {
        self.analysis = None;
        self.open_dir(t.cwd, false);
        self.come_back_later(t.scroll, t.selected.as_ref());
        self.back = t.back;
        self.forward = t.forward;
        // (Where every folder has its own, this one has them already.)
        if !self.options.own_views {
            self.sort = t.sort;
            self.descending = t.descending;
            self.mode = t.mode;
        }
        self.disk_mode = t.disk_mode;
        self.refresh_view();
        self.selected = t
            .selected
            .and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
        self.scroll = t.scroll;
    }

    fn switch_tab(&mut self, i: usize) {
        if i == self.active || i >= self.tabs.len() {
            return;
        }
        let cur = self.snapshot_tab();
        let target = std::mem::replace(&mut self.tabs[i], TabState::new(PathBuf::new(), self.mode));
        self.tabs[self.active] = cur;
        self.active = i;
        self.restore_tab(target);
    }

    /// Opens `dir` in a new tab right of the current one, shown now or left in the background.
    fn new_tab(&mut self, dir: PathBuf, show: bool) {
        if show {
            let cur = self.snapshot_tab();
            self.tabs[self.active] = cur;
            self.tabs
                .insert(self.active + 1, TabState::new(PathBuf::new(), self.mode));
            self.active += 1;
            self.restore_tab(TabState::new(dir, self.options.view));
        } else {
            let mode = self.options.view;
            self.tabs.insert(self.active + 1, TabState::new(dir, mode));
        }
    }

    /// Closes tab `i`; returns false for the last tab (the window closes instead).
    fn close_tab(&mut self, i: usize) -> bool {
        if self.tabs.len() <= 1 || i >= self.tabs.len() {
            return false;
        }
        let dir = match i == self.active {
            true => self.cwd.clone(),
            false => self.tabs[i].cwd.clone(),
        };
        self.closed.push(dir);
        if i == self.active {
            let next = if i + 1 < self.tabs.len() {
                i + 1
            } else {
                i - 1
            };
            let target = std::mem::replace(
                &mut self.tabs[next],
                TabState::new(PathBuf::new(), self.mode),
            );
            self.tabs.remove(i);
            self.active = if next > i { i } else { next };
            self.restore_tab(target);
        } else {
            self.tabs.remove(i);
            if i < self.active {
                self.active -= 1;
            }
        }
        true
    }

    fn tab_title(&self, i: usize) -> String {
        let p = if i == self.active {
            &self.cwd
        } else {
            &self.tabs[i].cwd
        };
        folder_label(p)
    }

    /// Tab rectangles and the "+" button.
    fn tab_rects(&self, size: (f32, f32)) -> (Vec<Rect>, Rect) {
        let x0 = self.main_x();
        // Left of the "+" button, room to drag the window by, and the caption buttons.
        let avail = size.0 - x0 - 40.0 - 48.0 - crow_ui::caption::WIDTH;
        let n = self.tabs.len().max(1) as f32;
        let w = (avail / n).clamp(96.0, TAB_W);
        let rects: Vec<Rect> = (0..self.tabs.len())
            .map(|i| Rect::new(x0 + i as f32 * (w + 4.0), TAB_Y, w, TAB_H))
            .collect();
        let px = rects.last().map_or(x0, |r| r.right() + 4.0);
        (rects, Rect::new(px, TAB_Y, TAB_H, TAB_H))
    }

    fn tab_close(r: Rect) -> Rect {
        Rect::new(r.right() - 28.0, r.y + 4.0, 24.0, r.h - 8.0)
    }

    fn draw_tabs(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (rects, plus) = self.tab_rects(size);
        for (i, r) in rects.iter().enumerate() {
            let active = i == self.active;
            let hover = matches!(self.hover, Some(Hit::Tab(k) | Hit::TabClose(k)) if k == i);
            let folder = if active { &self.cwd } else { &self.tabs[i].cwd };
            if self.drop_hover.as_ref() == Some(folder) && !active {
                c.fill_round_rect(*r, 9.0, ACCENT.with_alpha(0.25));
                c.stroke_round_rect(r.inset(0.75, 0.75), 8.25, ACCENT, 1.5);
            }
            if active {
                c.fill_round_rect(*r, 9.0, CARD_HOVER);
                c.fill_round_rect(
                    Rect::new(r.x + 12.0, r.bottom() - 3.0, r.w - 24.0, 2.0),
                    1.0,
                    ACCENT,
                );
            } else if hover {
                c.fill_round_rect(*r, 9.0, CARD);
            }
            c.text(
                &utf16("\u{E8B7}"),
                &self.st.glyph_small,
                Rect::new(r.x + 8.0, r.y, 18.0, r.h),
                if active { ACCENT } else { MUTED },
            );
            let show_close = active || hover;
            let tw = r.w - 34.0 - if show_close { 26.0 } else { 6.0 };
            c.text(
                &utf16(&self.tab_title(i)),
                &self.st.crumb,
                Rect::new(r.x + 30.0, r.y, tw, r.h),
                if active { TEXT } else { MUTED },
            );
            if show_close {
                let cr = Self::tab_close(*r);
                if self.hover == Some(Hit::TabClose(i)) {
                    c.fill_round_rect(cr, 6.0, CARD_HOVER);
                }
                c.text(&utf16("\u{E711}"), &self.st.glyph_small, cr, MUTED);
            }
        }
        if self.hover == Some(Hit::NewTab) {
            c.fill_round_rect(plus, 9.0, CARD);
        }
        c.text(&utf16("\u{E710}"), &self.st.glyph_small, plus, TEXT);
    }

    /// Reads what the preview pane shows for the selection (when it changed). Returns the
    /// thumbnail to ask the worker for: (key, path).
    fn update_preview(&mut self, d: u32) -> Option<(String, String)> {
        if !self.looks_closely() {
            return None;
        }
        let Some(e) = self.selected_entry().cloned() else {
            self.preview = None;
            return None;
        };
        // Windows' preview handler is looked for where the pane shows it (not the strip).
        let rich = !e.is_dir && !self.elsewhere() && !self.desktop && self.preview_shown();
        if let Some(p) = self.preview.as_mut().filter(|p| p.path == e.path) {
            if rich && !p.looked {
                p.look_for_handler();
            }
            return None;
        }
        let px = dpi::to_px(96.0, d).max(32) as u32;
        let icon = files::icon(&e.path.to_string_lossy(), px).and_then(|b| {
            let scale = dpi::BASE_DPI as f32 * b.width as f32 / 96.0;
            self.renderer
                .image_from_pixels(
                    &Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    },
                    scale,
                )
                .ok()
        });
        let mut info = preview::Info::read(
            e.path.clone(),
            e.name.clone(),
            self.type_text(&e),
            e.is_dir,
            e.size,
            e.modified,
            &self.renderer,
            icon,
        );
        let on_disk = !e.is_dir && !self.elsewhere();
        if rich {
            info.look_for_handler();
        }
        let want = on_disk.then(|| (info.key(), e.path.to_string_lossy().into_owned()));
        info.thumb_pending = want.is_some();
        self.preview = Some(info);
        want
    }

    fn set_preview_thumb(&mut self, key: &str, px: Option<crow_win32::shell::Bgra>) {
        let Some(p) = self.preview.as_mut().filter(|p| p.key() == key) else {
            return; // the selection moved on
        };
        p.thumb_pending = false;
        p.thumb = px.and_then(|b| {
            self.renderer
                .image_from_pixels(
                    &Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    },
                    dpi::BASE_DPI as f32,
                )
                .ok()
        });
    }

    fn analysis_area(&self, size: (f32, f32)) -> Rect {
        let x = self.main_x();
        Rect::new(
            x,
            COLS_Y,
            size.0 - x - M,
            (size.1 - COLS_Y - self.foot() - 8.0).max(0.0),
        )
    }

    fn set_hover(&mut self, hit: Option<Hit>) {
        self.hover = hit;
        if let Some(a) = &mut self.analysis {
            a.hover = match hit {
                Some(Hit::Analyze(h)) => Some(h),
                _ => None,
            };
        }
    }

    fn table(&self, size: (f32, f32)) -> Rect {
        if self.desktop {
            return self.desk_area;
        }
        let x = self.main_x();
        // Only the views with columns need room for their titles.
        let top = match self.mode.rows() && !is_options(&self.cwd) {
            true => COLS_Y + COLS_H,
            false => COLS_Y,
        };
        Rect::new(
            x,
            top,
            self.content_right(size) - x,
            (size.1 - top - self.foot()).max(0.0),
        )
    }

    /// Desktop mode: what Windows calls a file.
    fn named(&mut self, path: &str, name: String) {
        match self.desk.names.get_mut(Path::new(path)) {
            Some(n) if *n != name => {
                *n = name;
                self.unkept = true;
            }
            _ => {}
        }
    }

    fn add_thumb(&mut self, path: String, px: Option<crow_win32::shell::Bgra>) {
        if !self.pending.remove(&path) {
            return; // from a folder we left
        }
        if self.desktop {
            let look = look_of(px.as_ref().map(|b| b.data.as_slice()));
            let before = self.thumb_looks.insert(path.clone(), look);
            if before == Some(look) && self.thumbs.contains_key(&path) {
                return; // as it was
            }
            self.unkept = true;
        }
        let img = px.and_then(|b| {
            self.renderer
                .image_from_pixels(
                    &Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    },
                    dpi::BASE_DPI as f32,
                )
                .ok()
        });
        self.thumbs.insert(path, img);
    }

    /// The toolbar of a window this wide: its buttons, fewer in a narrow one, and how wide
    /// the path and the filter are.
    fn toolbar(&self, size: (f32, f32)) -> (usize, f32, f32) {
        toolbar(size.0 - M - self.main_x())
    }

    fn nav_buttons(&self, size: (f32, f32)) -> Vec<(Nav, Rect)> {
        let x = self.main_x();
        let all = [
            Nav::Back,
            Nav::Forward,
            Nav::Up,
            Nav::Refresh,
            Nav::NewFolder,
            Nav::ViewMode,
            Nav::Preview,
        ];
        (all.into_iter().enumerate())
            .take(self.toolbar(size).0)
            .map(|(i, n)| (n, Rect::new(x + i as f32 * 40.0, BAR_Y, BAR_H, BAR_H)))
            .collect()
    }

    fn path_field(&self, size: (f32, f32)) -> Rect {
        let (buttons, w, _) = self.toolbar(size);
        let x = self.main_x() + buttons as f32 * 40.0 + 4.0;
        Rect::new(x, BAR_Y, w, BAR_H)
    }

    fn search_field(&self, size: (f32, f32)) -> Rect {
        let w = self.toolbar(size).2;
        Rect::new(size.0 - M - w, BAR_Y, w, BAR_H)
    }

    /// Breadcrumb segments (label, path, rect), dropping leading segments that do not fit.
    fn crumbs(&self, size: (f32, f32)) -> Vec<(String, PathBuf, Rect)> {
        let field = self.path_field(size);
        let mut parts: Vec<(String, PathBuf)> = Vec::new();
        let mut acc = PathBuf::new();
        let virt = !self.elsewhere() && is_virtual(&self.cwd);
        if virt {
            parts.push((folder_label(&self.cwd), self.cwd.clone()));
        }
        for c in self.cwd.components().filter(|_| !virt) {
            acc.push(c.as_os_str());
            let label = match c {
                std::path::Component::Prefix(p) => {
                    let prefix = p.as_os_str().to_string_lossy().into_owned();
                    match self.network_crumb(&prefix) {
                        Some((server, at, share)) => {
                            parts.push((server, at));
                            share
                        }
                        None => prefix,
                    }
                }
                std::path::Component::RootDir => continue,
                _ if acc.as_os_str() == phone::ROOT => folder_label(&acc),
                other => other.as_os_str().to_string_lossy().into_owned(),
            };
            let mut path = acc.clone();
            if matches!(c, std::path::Component::Prefix(_)) {
                path.push("\\");
            }
            parts.push((label, path));
        }
        let widths: Vec<f32> = parts
            .iter()
            .map(|(l, _)| self.renderer.measure(&utf16(l), &self.st.crumb) + 16.0)
            .collect();
        let sep = 18.0;
        let avail = field.w - 16.0;
        let mut first = 0;
        while first + 1 < parts.len() {
            let total: f32 =
                widths[first..].iter().sum::<f32>() + sep * (parts.len() - first - 1) as f32;
            if total <= avail {
                break;
            }
            first += 1;
        }
        let mut x = field.x + 8.0;
        parts
            .into_iter()
            .zip(widths)
            .skip(first)
            .map(|((l, p), w)| {
                let r = Rect::new(x, field.y + 4.0, w, field.h - 8.0);
                x += w + sep;
                (l, p, r)
            })
            .collect()
    }

    /// Where the sidebar's places are drawn: above the Disk usage switch.
    fn side_area(&self, size: (f32, f32)) -> Rect {
        Rect::new(
            0.0,
            0.0,
            SIDEBAR_W,
            (self.disk_toggle(size).y - 8.0).max(0.0),
        )
    }

    fn side_max_scroll(&self, size: (f32, f32)) -> f32 {
        let content = self
            .side_rows()
            .last()
            .map_or(0.0, |r| r.bottom() + self.side_scroll);
        (content + 8.0 - self.side_area(size).h).max(0.0)
    }

    /// Sidebar rows, moved up by the sidebar's scroll.
    fn side_rows(&self) -> Vec<Rect> {
        let mut y = 12.0 - self.side_scroll;
        self.sidebar
            .iter()
            .map(|l| {
                let h = match l {
                    SideLine::Header(_) => 30.0,
                    SideLine::Place(p) if p.space.is_some() => SIDE_ROW + 10.0,
                    SideLine::Place(_) => SIDE_ROW,
                };
                let r = Rect::new(10.0, y, SIDEBAR_W - 20.0, h);
                y += h;
                r
            })
            .collect()
    }

    /// The Disk usage switch row at the bottom of the sidebar.
    fn disk_toggle(&self, size: (f32, f32)) -> Rect {
        Rect::new(10.0, size.1 - 14.0 - 40.0, SIDEBAR_W - 20.0, 40.0)
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if self.desktop {
            // What is under the name being changed is out of reach.
            if self.rename_box().is_some_and(|b| b.frame.contains(x, y)) {
                return None;
            }
            return (0..self.view.len())
                .find(|&k| self.tile(k, size).contains(x, y))
                .map(Hit::Row);
        }
        if let Some(list) = self.typed_list(size)
            && list.contains(x, y)
        {
            let row = ((y - list.y - 4.0) / typed::ROW_H).floor();
            let i = self.typed.first_shown() + row.max(0.0) as usize;
            let i = i.min(self.typed.first_shown() + self.typed.rows() - 1);
            return Some(Hit::Typed(i));
        }
        if self.disk_toggle(size).contains(x, y) {
            return Some(Hit::DiskUsage);
        }
        if let Some(p) = &self.pick
            && self.pick_area(size).contains(x, y)
        {
            return p.hit(x, y).map(Hit::Pick);
        }
        if x >= SIDEBAR_W && (TAB_Y..TAB_Y + TAB_H).contains(&y) {
            let (rects, plus) = self.tab_rects(size);
            for (i, r) in rects.iter().enumerate() {
                if r.contains(x, y) {
                    let close_shown = i == self.active
                        || self
                            .hover
                            .is_some_and(|h| matches!(h, Hit::Tab(k) | Hit::TabClose(k) if k == i));
                    if close_shown && Self::tab_close(*r).contains(x, y) {
                        return Some(Hit::TabClose(i));
                    }
                    return Some(Hit::Tab(i));
                }
            }
            return plus.contains(x, y).then_some(Hit::NewTab);
        }
        if x < SIDEBAR_W {
            if y >= self.side_area(size).bottom() {
                return None;
            }
            return self
                .side_rows()
                .iter()
                .zip(&self.sidebar)
                .position(|(r, l)| {
                    let one = match l {
                        SideLine::Place(_) => true,
                        // Its name opens it.
                        SideLine::Header(h) => *h == HEAD_PC && self.pick.is_none(),
                    };
                    one && r.contains(x, y)
                })
                .map(Hit::Side);
        }
        if let Some((n, _)) = self
            .nav_buttons(size)
            .iter()
            .find(|(_, r)| r.contains(x, y))
        {
            return Some(Hit::Nav(*n));
        }
        if self.path_edit.is_none()
            && let Some(i) = self
                .crumbs(size)
                .iter()
                .position(|(_, _, r)| r.contains(x, y))
        {
            return Some(Hit::Crumb(i));
        }
        if self.path_edit.is_none() {
            let crumbs = self.crumbs(size);
            let last = crumbs.len().saturating_sub(1);
            let i = crumbs[..last]
                .iter()
                .position(|(_, _, r)| Rect::new(r.right(), r.y, 18.0, r.h).contains(x, y));
            if let Some(i) = i {
                return Some(Hit::CrumbMore(i));
            }
        }
        if self.path_field(size).contains(x, y) {
            return Some(Hit::PathField);
        }
        if self.search_field(size).contains(x, y) {
            return Some(Hit::Search);
        }
        if self.on_scrollbar(size, x, y) {
            return Some(Hit::Scroll);
        }
        if let Some(h) = self.strip_hit(size, x, y) {
            return h;
        }
        if let Some(a) = &self.analysis {
            return a.hit(self.analysis_area(size), x, y).map(Hit::Analyze);
        }
        if is_options(&self.cwd) {
            return self.options_hit(size, x, y);
        }
        if let Some(i) = self.edge_at(size, x, y) {
            return Some(Hit::Edge(i));
        }
        if self.mode.rows()
            && let Some((s, _)) = self.columns(size).iter().find(|(_, r)| r.contains(x, y))
        {
            return Some(Hit::Column(*s));
        }
        self.list_hit(size, x, y)
    }

    /// Reads the icons of what is seen. The shell takes a few milliseconds for one: those that
    /// don't fit into `most` are left for the next frame (`false`).
    fn ensure_icons(&mut self, size: (f32, f32), d: u32, most: Duration) -> bool {
        if self.desktop {
            return true; // it has thumbnails of everything
        }
        let started = std::time::Instant::now();
        self.ensure_arrow(d);
        let px = dpi::to_px(ICON, d).max(16) as u32;
        if px != self.icon_px {
            self.icons.clear();
            self.icon_px = px;
            let kept = kept::items(KEPT_FILE_ICONS, &px.to_string());
            self.kept_icons = kept.into_iter().map(|i| (i.name.clone(), i)).collect();
        }
        let wanted: Vec<(String, String)> = self
            .visible(size)
            .map(|k| &self.entries[self.view[k]])
            .map(|e| (icon_key(e), e.path.to_string_lossy().into_owned()))
            .collect();
        let inside = self.elsewhere();
        if self.icons.len() > ICONS_MOST {
            let seen: HashSet<&str> = wanted.iter().map(|w| w.0.as_str()).collect();
            self.icons.retain(|k, _| seen.contains(k.as_str()));
        }
        for (key, path) in wanted {
            if self.icons.contains_key(&key) {
                continue;
            }
            if started.elapsed() > most {
                return false;
            }
            if inside {
                // It is not on the disk: the icon of its kind.
                let is_dir = !key.starts_with('.')
                    && self
                        .entries
                        .iter()
                        .any(|e| e.is_dir && e.path.to_string_lossy() == *path);
                let icon = crow_win32::icon::of_kind(&path, is_dir);
                let img = icon.and_then(|i| self.renderer.image_from_icon(&i).ok());
                self.icons.insert(key, img);
                continue;
            }
            let img = match self.kept_icons.get(&key) {
                // As it was; it is looked at again in a moment.
                Some(i) => {
                    self.recheck.push((key.clone(), path));
                    self.icon_image(i.width, i.height, i.data.clone())
                }
                None => {
                    self.icons_new = true;
                    files::icon(&path, px).and_then(|b| self.icon_image(b.width, b.height, b.data))
                }
            };
            self.icons.insert(key, img);
        }
        true
    }

    fn icon_image(&self, width: u32, height: u32, data: Vec<u8>) -> Option<Image> {
        let dpi = dpi::BASE_DPI as f32 * width as f32 / ICON;
        let pixels = Pixels {
            width,
            height,
            data,
        };
        self.renderer.image_from_pixels(&pixels, dpi).ok()
    }

    /// An icon that was kept, read again: whether it is another one by now.
    fn rechecked(&mut self, key: &str, px: Option<crow_win32::shell::Bgra>) -> bool {
        let Some(b) = px.filter(|b| self.kept_icons.get(key).is_none_or(|i| i.data != b.data))
        else {
            return false;
        };
        self.kept_icons.remove(key);
        let img = self.icon_image(b.width, b.height, b.data);
        self.icons.insert(key.to_string(), img);
        self.icons_new = true;
        true
    }

    /// The icons and type names to be there at once the next time: those of this window, and
    /// of the ones before it as far as there is room.
    fn icons_to_keep(&mut self) -> Vec<kept::Item> {
        self.icons_new = false;
        let mut all: Vec<kept::Item> = self
            .icons
            .iter()
            .filter_map(|(key, img)| {
                let p = img.as_ref()?.pixels()?;
                Some(kept::Item {
                    name: key.clone(),
                    width: p.width,
                    height: p.height,
                    data: p.data,
                    ..Default::default()
                })
            })
            .collect();
        let before = self.kept_icons.iter();
        all.extend(
            before
                .filter(|(k, _)| !self.icons.contains_key(*k))
                .map(|(_, i)| i.clone()),
        );
        all.truncate(KEPT_MOST);
        all
    }

    fn types_to_keep(&self) -> Vec<kept::Item> {
        let item = |(ext, name): (&String, &String)| kept::Item {
            name: ext.clone(),
            note: name.clone(),
            ..Default::default()
        };
        self.types.iter().take(KEPT_MOST).map(item).collect()
    }

    // --- drawing --------------------------------------------------------------------------

    fn draw(&self, c: &mut Canvas<'_>) {
        let size = c.size();
        let (w, h) = size;
        c.clear(Color::TRANSPARENT);
        if self.desktop {
            match &self.wall {
                Some(img) => c.image(img, Rect::new(0.0, 0.0, w, h), 1.0),
                None => c.fill_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(0, 0, 0, 1.0)),
            }
            self.draw_desktop(c, None);
            return;
        }
        c.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            if self.opaque {
                BASE_OPAQUE
            } else {
                crow_theme::window::base()
            },
        );
        c.fill_rect(Rect::new(0.0, 0.0, SIDEBAR_W, h), SIDEBAR_TINT);
        crow_ui::glass::sheen(c);
        let side = self.side_area(size);
        c.clip(side, |c| self.draw_sidebar(c, side));
        self.draw_disk_toggle(c, size);
        self.draw_tabs(c, size);
        if self.preview_shown() {
            let r = self.preview_rect(size);
            preview::draw(c, r, self.preview.as_ref(), &self.pst, &listing::size_text);
        }
        self.draw_toolbar(c, size);
        if let Some(p) = &self.pick {
            let hover = match self.hover {
                Some(Hit::Pick(id)) => Some(id),
                _ => None,
            };
            p.draw(c, &self.renderer, self.pick_area(size), hover);
        }
        if let Some(a) = &self.analysis {
            a.draw(c, &self.renderer, self.analysis_area(size));
            self.draw_status(c, size);
            self.draw_typed(c, size);
            return;
        }

        if is_options(&self.cwd) {
            self.draw_options(c, size);
        } else {
            self.draw_list(c, size);
        }
        self.draw_scrollbar(c, size, self.bar_held.is_some());
        if self.options.strip {
            self.draw_strip(c, size);
        }
        self.draw_status(c, size);
        self.draw_typed(c, size);
    }

    /// Where the list of what was typed into the path bar is, while it is open.
    fn typed_list(&self, size: (f32, f32)) -> Option<Rect> {
        let rows = self.typed.rows();
        if self.path_edit.is_none() || self.typed.at.is_none() || rows == 0 {
            return None;
        }
        let f = self.path_field(size);
        let h = rows as f32 * typed::ROW_H + 8.0;
        Some(Rect::new(f.x, f.bottom() + 4.0, f.w, h))
    }

    fn draw_typed(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let Some(r) = self.typed_list(size) else {
            return;
        };
        c.fill_round_rect(r, 10.0, BASE_OPAQUE);
        c.fill_round_rect(r, 10.0, CARD);
        c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        let first = self.typed.first_shown();
        let shown = self.typed.list.iter().enumerate().skip(first);
        for (row, (i, t)) in shown.take(self.typed.rows()).enumerate() {
            let line = Rect::new(
                r.x + 4.0,
                r.y + 4.0 + row as f32 * typed::ROW_H,
                r.w - 8.0,
                typed::ROW_H,
            );
            if self.typed.at == Some(i) {
                c.fill_round_rect(line, 7.0, SELECTED);
            } else if self.hover == Some(Hit::Typed(i)) {
                c.fill_round_rect(line, 7.0, CARD_HOVER);
            }
            c.text(&utf16(t), &self.st.crumb, line.inset(10.0, 0.0), TEXT);
        }
    }

    fn draw_disk_toggle(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let r = self.disk_toggle(size);
        c.fill_rect(Rect::new(r.x + 6.0, r.y - 8.0, r.w - 12.0, 1.0), BORDER);
        if self.disk_mode {
            c.fill_round_rect(r, 8.0, SELECTED);
        } else if self.hover == Some(Hit::DiskUsage) {
            c.fill_round_rect(r, 8.0, CARD);
        }
        c.text(
            &utf16("\u{EB05}"),
            &self.st.glyph,
            Rect::new(r.x + 8.0, r.y, 22.0, r.h),
            if self.disk_mode { ACCENT } else { TEXT },
        );
        c.text(
            &utf16("Disk usage"),
            &self.st.side,
            Rect::new(r.x + 38.0, r.y, r.w - 90.0, r.h),
            TEXT,
        );
        let sw = Rect::new(
            r.right() - 10.0 - 36.0,
            r.y + (r.h - 20.0) / 2.0,
            36.0,
            20.0,
        );
        c.fill_round_rect(
            sw,
            10.0,
            if self.disk_mode {
                ACCENT
            } else {
                Color::rgba(255, 255, 255, 0.16)
            },
        );
        let kx = if self.disk_mode {
            sw.right() - 10.0
        } else {
            sw.x + 10.0
        };
        c.fill_ellipse(kx, sw.y + 10.0, 7.0, 7.0, TEXT);
    }

    fn draw_sidebar(&self, c: &mut Canvas<'_>, side: Rect) {
        let as_tree = self.options.tree;
        // In the tree the same folder may be there twice: it is shown where it was opened.
        let shown = self.shown_line();
        for (i, (line, r)) in self.sidebar.iter().zip(self.side_rows()).enumerate() {
            // An open folder of the tree may have thousands in it.
            if r.bottom() < side.y || r.y > side.bottom() {
                continue;
            }
            match line {
                SideLine::Header(t) => {
                    if self.hover == Some(Hit::Side(i)) {
                        let row = Rect::new(r.x, r.y + 4.0, r.w, r.h - 4.0);
                        c.fill_round_rect(row, 8.0, CARD);
                    }
                    c.text(
                        &utf16(t),
                        &self.st.side_head,
                        Rect::new(r.x + 10.0, r.y + 8.0, r.w, 22.0),
                        FAINT,
                    );
                }
                SideLine::Place(p) => {
                    let active = match as_tree {
                        true => shown == Some(i),
                        false => self.cwd == p.path,
                    };
                    let row = Rect::new(r.x, r.y + 1.0, r.w, SIDE_ROW - 2.0);
                    if active {
                        c.fill_round_rect(row, 8.0, CARD_HOVER);
                        c.fill_round_rect(
                            Rect::new(row.x, row.y + 9.0, 3.0, row.h - 18.0),
                            1.5,
                            ACCENT,
                        );
                    } else if self.hover == Some(Hit::Side(i)) {
                        c.fill_round_rect(row, 8.0, CARD);
                    }
                    if self.drop_hover.as_ref() == Some(&p.path) {
                        c.fill_round_rect(row, 8.0, ACCENT.with_alpha(0.25));
                        c.stroke_round_rect(row.inset(0.75, 0.75), 7.25, ACCENT, 1.5);
                    }
                    // In the tree: moved in by its depth, after its chevron.
                    let mut shift = 0.0;
                    if let Some(t) = &p.twig {
                        let x = row.x + indent(t.depth) + 2.0;
                        shift = indent(t.depth) + tree::CHEVRON_W + 2.0;
                        let chevron = match t.fold {
                            tree::Fold::Leaf => None,
                            tree::Fold::Closed => Some('\u{E76C}'),
                            tree::Fold::Open => Some('\u{E70D}'),
                        };
                        if let Some(g) = chevron {
                            c.text(
                                &utf16(&g.to_string()),
                                &self.st.glyph_small,
                                Rect::new(x, row.y, tree::CHEVRON_W, row.h),
                                MUTED,
                            );
                        }
                        let keys = self.tree.keys && self.tree.cursor.as_ref() == Some(&t.node);
                        if keys {
                            c.stroke_round_rect(row.inset(0.5, 0.5), 7.5, MUTED, 1.0);
                        }
                    }
                    let ink = if p.hidden { MUTED } else { TEXT };
                    c.text(
                        &utf16(&p.glyph.to_string()),
                        &self.st.glyph,
                        Rect::new(row.x + 8.0 + shift, row.y, 22.0, row.h),
                        ink,
                    );
                    c.text(
                        &utf16(&p.label),
                        &self.st.side,
                        Rect::new(row.x + 38.0 + shift, row.y, row.w - 44.0 - shift, row.h),
                        ink,
                    );
                    if let Some((free, total)) = p.space {
                        let (x, w) = (row.x + 38.0 + shift, row.w - 52.0 - shift);
                        let bar = Rect::new(x, row.y + row.h + 1.0, w, 4.0);
                        let used = 1.0 - free as f32 / total.max(1) as f32;
                        c.fill_round_rect(bar, 2.0, BORDER);
                        c.fill_round_rect(
                            Rect::new(bar.x, bar.y, bar.w * used, bar.h),
                            2.0,
                            if used > 0.9 { RED } else { ACCENT },
                        );
                    }
                }
            }
        }
    }

    fn draw_toolbar(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        for (nav, r) in self.nav_buttons(size) {
            let enabled = match nav {
                Nav::Back => !self.back.is_empty(),
                Nav::Forward => !self.forward.is_empty(),
                Nav::Up if pc::holds_places(&self.cwd) => false,
                Nav::Up => {
                    self.cwd.parent().is_some()
                        || self.pick.is_none()
                            && !is_virtual(&self.cwd)
                            && pc::above(&self.cwd).is_some()
                }
                Nav::Refresh | Nav::NewFolder | Nav::ViewMode | Nav::Preview => true,
            };
            if nav == Nav::Preview && self.preview_on {
                c.fill_round_rect(r, 9.0, SELECTED);
            } else if enabled && self.hover == Some(Hit::Nav(nav)) {
                c.fill_round_rect(r, 9.0, CARD_HOVER);
            }
            let g = match nav {
                Nav::Back => '\u{E72B}',
                Nav::Forward => '\u{E72A}',
                Nav::Up => '\u{E74A}',
                Nav::Refresh => '\u{E72C}',
                Nav::NewFolder => '\u{E8F4}',
                Nav::ViewMode => match self.mode {
                    m if m.rows() => '\u{F0E2}',
                    _ => '\u{EA37}',
                },
                Nav::Preview => '\u{E8A1}',
            };
            c.text(
                &utf16(&g.to_string()),
                &self.st.glyph,
                r,
                if enabled { TEXT } else { FAINT },
            );
        }
        let f = self.path_field(size);
        c.fill_round_rect(f, 10.0, CARD);
        if let Some(e) = &self.path_edit {
            c.stroke_round_rect(f.inset(0.5, 0.5), 9.5, ACCENT, 1.5);
            self.draw_path_edit(c, f, e);
        } else {
            c.stroke_round_rect(f.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        }
        let crumbs = if self.path_edit.is_some() {
            Vec::new()
        } else {
            self.crumbs(size)
        };
        for (i, (label, _, r)) in crumbs.iter().enumerate() {
            if self.hover == Some(Hit::CrumbMore(i)) {
                let at = Rect::new(r.right(), r.y, 18.0, r.h);
                c.fill_round_rect(at, 7.0, CARD_HOVER);
            }
            if self.hover == Some(Hit::Crumb(i)) {
                c.fill_round_rect(*r, 7.0, CARD_HOVER);
            }
            let last = i + 1 == crumbs.len();
            c.text(
                &utf16(label),
                &self.st.crumb,
                r.inset(8.0, 0.0),
                if last { TEXT } else { MUTED },
            );
            if !last {
                c.text(
                    &utf16("\u{E76C}"),
                    &self.st.glyph_small,
                    Rect::new(r.right(), r.y, 18.0, r.h),
                    FAINT,
                );
            }
        }
        let s = self.search_field(size);
        c.fill_round_rect(s, 10.0, CARD);
        match self.searching {
            true => c.stroke_round_rect(s.inset(0.5, 0.5), 9.5, ACCENT, 1.5),
            false => c.stroke_round_rect(s.inset(0.5, 0.5), 9.5, BORDER, 1.0),
        }
        c.stroke_ellipse(s.x + 17.0, s.y + 17.0, 5.5, 5.5, MUTED, 1.5);
        c.line(
            (s.x + 21.0, s.y + 21.0),
            (s.x + 24.5, s.y + 24.5),
            MUTED,
            1.6,
        );
        let tr = Rect::new(s.x + 32.0, s.y, s.w - 40.0, s.h);
        if self.query.is_empty() {
            let name = folder_label(&self.cwd);
            c.text(
                &utf16(&format!("Filter {name}")),
                &self.st.search,
                tr,
                FAINT,
            );
            if self.searching {
                c.fill_rect(Rect::new(tr.x - 2.0, s.y + 10.0, 1.5, 16.0), ACCENT);
            }
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.st.search, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.st.search).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, s.y + 10.0, 1.5, 16.0), ACCENT);
        }
    }

    /// The path as text: selected (all of it) or with the caret, scrolled to keep the caret
    /// in view.
    fn draw_path_edit(&self, c: &mut Canvas<'_>, f: Rect, e: &pathbar::PathEdit) {
        let tr = f.inset(12.0, 0.0);
        let text = utf16(&e.text);
        let full = self.renderer.measure(&text, &self.st.crumb);
        let caret_x = self
            .renderer
            .measure(&utf16(&e.text[..e.caret]), &self.st.crumb);
        let shift = (caret_x - (tr.w - 8.0)).max(0.0);
        let selected = self.selected_x(e, &self.st.crumb);
        c.clip(tr, |c| {
            if let Some((x, w)) = selected {
                c.fill_round_rect(
                    Rect::new(tr.x - shift + x - 2.0, f.y + 8.0, w + 4.0, f.h - 16.0),
                    4.0,
                    ACCENT.with_alpha(0.45),
                );
            }
            c.text(
                &text,
                &self.st.crumb,
                Rect::new(tr.x - shift, f.y, full + 40.0, f.h),
                TEXT,
            );
            if selected.is_none() {
                c.fill_rect(
                    Rect::new(tr.x - shift + caret_x, f.y + 9.0, 1.5, f.h - 18.0),
                    ACCENT,
                );
            }
        });
    }

    /// Where the selection of a line of text begins, and how wide it is.
    fn selected_x(&self, e: &pathbar::PathEdit, style: &TextStyle) -> Option<(f32, f32)> {
        let s = e.selection();
        let x = |at: usize| self.renderer.measure(&utf16(&e.text[..at]), style);
        (!s.is_empty()).then(|| (x(s.start), x(s.end) - x(s.start)))
    }

    /// The desktop's in-place rename field, under the icon.
    fn draw_desk_rename(&self, c: &mut Canvas<'_>, b: &rename::EditBox, e: &pathbar::PathEdit) {
        let measure = |s: &str| self.measure_name(s);
        c.fill_rect(b.frame, DESK_EDIT);
        c.stroke_round_rect(b.frame.inset(0.5, 0.5), 0.0, DESK_EDIT_EDGE, 1.0);
        let sel = e.selection();
        let caret = b.caret(e.caret, &e.text, &measure);
        c.clip(b.inside(), |c| {
            for r in b.selected(sel.clone(), &e.text, &measure) {
                c.fill_rect(r, DESK_EDIT_SELECTED);
            }
            let white = Color::rgba(255, 255, 255, 1.0);
            for (_, bytes, r) in b.lines() {
                // The width is the line's own: nothing to cut off but a trailing space.
                let r = Rect { w: 1000.0, ..r };
                c.text(&utf16(&e.text[bytes]), &self.st.desk_edit, r, white);
            }
            if sel.is_empty() {
                let x = caret.x.round();
                c.fill_rect(Rect { x, ..caret }.inset(0.0, 1.0), white);
            }
        });
    }

    /// The in-place rename field: a box with the name, selected or with a caret.
    fn draw_rename(&self, c: &mut Canvas<'_>, f: Rect, e: &pathbar::PathEdit) {
        self.draw_edit(c, f, e, &self.st.cell, 8.0);
    }

    /// A box with a line of text being typed, `pad` from its edges.
    fn draw_edit(
        &self,
        c: &mut Canvas<'_>,
        f: Rect,
        e: &pathbar::PathEdit,
        style: &TextStyle,
        pad: f32,
    ) {
        c.fill_round_rect(f, 6.0, BASE_OPAQUE);
        c.stroke_round_rect(f.inset(0.5, 0.5), 5.5, ACCENT, 1.0);
        let tr = f.inset(pad, 0.0);
        let text = utf16(&e.text);
        let full = self.renderer.measure(&text, style);
        let caret_x = self.renderer.measure(&utf16(&e.text[..e.caret]), style);
        let shift = (caret_x - (tr.w - 6.0)).max(0.0);
        let mid = f.y + f.h / 2.0;
        let selected = self.selected_x(e, style);
        c.clip(tr, |c| {
            if let Some((x, w)) = selected {
                c.fill_round_rect(
                    Rect::new(tr.x - shift + x - 1.0, mid - 9.0, w + 2.0, 18.0),
                    3.0,
                    ACCENT.with_alpha(0.45),
                );
            }
            c.text(
                &text,
                style,
                Rect::new(tr.x - shift, f.y, full + 40.0, f.h),
                TEXT,
            );
            if selected.is_none() {
                c.fill_rect(
                    Rect::new(tr.x - shift + caret_x, mid - 8.0, 1.5, 16.0),
                    ACCENT,
                );
            }
        });
    }

    /// The byte offset in the edited path nearest to `x`.
    fn path_caret_at(&self, size: (f32, f32), x: f32) -> usize {
        let Some(e) = &self.path_edit else { return 0 };
        let tr = self.path_field(size).inset(12.0, 0.0);
        let x = x - tr.x;
        let mut best = 0;
        for (i, _) in e.text.char_indices().chain([(e.text.len(), ' ')]) {
            let w = self.renderer.measure(&utf16(&e.text[..i]), &self.st.crumb);
            if w - 3.0 > x {
                break;
            }
            best = i;
        }
        best
    }

    /// The item on the desktop whose name is being changed.
    fn renamed_at(&self) -> Option<usize> {
        let r = self.rename.as_ref().filter(|_| self.desktop)?;
        (0..self.view.len()).find(|&k| self.path_at(k).is_some_and(|p| r.is(p)))
    }

    /// Where the parts of a desktop item are; `edit` is the box its name is changed in.
    fn desk_item(&self, k: usize, edit: Option<&rename::EditBox>) -> DeskItem {
        let e = &self.entries[self.view[k]];
        let cell = self.tile(k, (0.0, 0.0));
        let (icon, label) = self.desk.parts(cell);
        let name = self.desk.names.get(&e.path).unwrap_or(&e.name);
        let selected = self.is_sel(k);
        // The whole name of the one selected item; two lines of the others.
        let full = selected && self.marked.len() <= 1;
        let text_h = self.desk.name_height(name, || {
            self.renderer
                .measure_height(&utf16(name), &self.st.desk, label.w)
                .ceil()
        });
        let label = Rect {
            h: if full { text_h } else { text_h.min(label.h) },
            ..label
        };
        let bottom = edit.map_or(label.bottom(), |b| b.frame.bottom());
        let around = Rect::new(cell.x + 1.0, cell.y, cell.w - 2.0, bottom + 2.0 - cell.y);
        // Everything that is drawn of it, shadows included.
        let mut area = desk::union(cell, around);
        if let Some(b) = edit {
            area = desk::union(area, b.frame);
        }
        DeskItem {
            icon,
            label,
            around,
            area: Rect::new(area.x - 1.0, area.y - 1.0, area.w + 2.0, area.h + 2.0),
            selected,
        }
    }

    /// What the desktop shows now, for finding out what changed since it was last drawn.
    fn desk_shown(&self) -> desk::Shown {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let renamed = self.renamed_at();
        let edit = self.rename_box();
        let mut shown = desk::Shown {
            band: self.desk.band.as_ref().map(desk::Band::rect),
            ..Default::default()
        };
        for k in 0..self.view.len() {
            let e = &self.entries[self.view[k]];
            let edit = edit.as_ref().filter(|_| renamed == Some(k));
            let item = self.desk_item(k, edit);
            let mut h = DefaultHasher::new();
            e.path.hash(&mut h);
            let key = h.finish();
            self.desk.names.get(&e.path).hash(&mut h);
            let path = e.path.to_string_lossy();
            let thumb = self.thumbs.get(path.as_ref());
            let thumb = thumb.and(self.thumb_looks.get(path.as_ref()));
            let dropping = self.dropping_on(e);
            let hover = self.hover == Some(Hit::Row(k));
            (item.selected, hover, dropping).hash(&mut h);
            (self.cut.contains(&e.path), thumb).hash(&mut h);
            if let (Some(_), Some(r)) = (edit, &self.rename) {
                (&r.edit.text, r.edit.caret, r.edit.selection()).hash(&mut h);
            }
            shown.items.insert(key, (h.finish(), item.area));
        }
        self.said_shown(&mut shown);
        shown
    }

    /// The desktop's icons: big icons (thumbnails for pictures) over the wallpaper, white
    /// names with a shadow, selection in translucent white. `only` those that reach into a
    /// part of the window, which is all that shows.
    fn draw_desktop(&self, c: &mut Canvas<'_>, only: Option<Rect>) {
        let white = Color::rgba(255, 255, 255, 1.0);
        // Windows' colors for items of the desktop.
        let light = |a: f32| Color::rgba(160, 208, 255, a);
        // The one selected item last, or the one being renamed: its whole name may reach over
        // its neighbors.
        let renamed = self.renamed_at();
        let edit = self.rename.as_ref().zip(self.rename_box());
        let alone = self.selected.filter(|_| self.marked.len() <= 1);
        let last = renamed.or(alone);
        let others = (0..self.view.len()).filter(|k| Some(*k) != last);
        for k in others.chain(last.filter(|k| *k < self.view.len())) {
            let e = &self.entries[self.view[k]];
            let edit = edit.as_ref().filter(|_| renamed == Some(k));
            let item = self.desk_item(k, edit.map(|(_, b)| b));
            if only.is_some_and(|o| !desk::overlap(o, item.area)) {
                continue;
            }
            let DeskItem {
                icon: ir,
                label,
                around,
                selected,
                ..
            } = item;
            let name = utf16(self.desk.names.get(&e.path).unwrap_or(&e.name));
            let hover = self.hover == Some(Hit::Row(k));
            let (fill, edge) = match (selected, hover) {
                _ if self.dropping_on(e) => (0.40, 0.70),
                (true, true) => (0.42, 0.65),
                (true, false) => (0.32, 0.50),
                (false, true) => (0.16, 0.28),
                _ => (0.0, 0.0),
            };
            if fill > 0.0 {
                c.fill_round_rect(around, 3.0, light(fill));
                c.stroke_round_rect(around.inset(0.5, 0.5), 2.5, light(edge), 1.0);
            }
            let faded = if self.cut.contains(&e.path) { 0.5 } else { 1.0 };
            let path = e.path.to_string_lossy();
            match self.thumbs.get(path.as_ref()) {
                Some(Some(img)) => {
                    let (iw, ih) = img.size();
                    let (iw, ih) = (iw.max(1) as f32, ih.max(1) as f32);
                    let s = (ir.w / iw).min(ir.h / ih);
                    let (w, h) = (iw * s, ih * s);
                    let dst = Rect::new(ir.x + (ir.w - w) / 2.0, ir.bottom() - h, w, h);
                    c.photo(img, dst, faded, false);
                }
                _ => {
                    let g = if e.is_dir { "\u{E8B7}" } else { "\u{E7C3}" };
                    c.text(&utf16(g), &self.st.glyph, ir, white);
                }
            }
            if matches!(e.ext().as_str(), "lnk" | "url")
                && let Some(arrow) = &self.desk.arrow
            {
                c.photo(arrow, ir, faded, false);
            }
            if let Some((r, b)) = edit {
                self.draw_desk_rename(c, b, &r.edit);
                continue;
            }
            // A soft shadow, so the name reads on any wallpaper.
            let shadow = [(0.0, 1.0, 0.55), (1.0, 1.0, 0.55), (0.0, 2.0, 0.25)];
            for (dx, dy, a) in shadow {
                let black = Color::rgba(0, 0, 0, a);
                c.text(&name, &self.st.desk, label.offset(dx, dy), black);
            }
            c.text(&name, &self.st.desk, label, white.with_alpha(faded));
        }
        if let Some(b) = &self.desk.band {
            let r = b.rect();
            c.fill_rect(r, Color::rgba(0, 120, 215, 0.30));
            c.stroke_round_rect(r.inset(0.5, 0.5), 0.0, Color::rgba(80, 170, 255, 0.9), 1.0);
        }
        self.draw_said(c, only);
    }

    /// Desktop mode: what is dragged would be dropped on an item.
    fn dropping_on(&self, e: &Entry) -> bool {
        let Some(hover) = &self.drop_hover else {
            return false;
        };
        hover == &e.path || is_recycle_bin(hover) && desk::is_recycle_bin(&e.path)
    }

    /// Where drags from elsewhere can drop, in client pixels: the list (the folder shown),
    /// then each visible folder entry and each sidebar place (checked first). `dragged` are
    /// the desktop's icons that are dragged themselves.
    fn drop_zones(
        &self,
        size: (f32, f32),
        d: u32,
        dragged: &[usize],
    ) -> Vec<crow_win32::dragdrop::Zone> {
        let px = |r: Rect| crow_win32::PxRect {
            left: dpi::to_px(r.x, d),
            top: dpi::to_px(r.y, d),
            right: dpi::to_px(r.right(), d),
            bottom: dpi::to_px(r.bottom(), d),
        };
        let zone = |r: Rect, folder: &Path| crow_win32::dragdrop::Zone {
            rect: px(r),
            folder: folder.to_path_buf(),
        };
        let mut z = Vec::new();
        // The tabs: into the folder of each.
        if !self.desktop {
            let (rects, _) = self.tab_rects(size);
            for (i, r) in rects.into_iter().enumerate() {
                let folder = match i == self.active {
                    true => &self.cwd,
                    false => &self.tabs[i].cwd,
                };
                if !is_virtual(folder) {
                    z.push(zone(r, folder));
                }
            }
            for (_, p, r) in self.crumbs(size) {
                if self.path_edit.is_none() && !is_virtual(&p) {
                    z.push(zone(r, &p));
                }
            }
        }
        if self.analysis.is_some() || self.error.is_some() {
            return z;
        }
        let t = self.table(size);
        let takes = self.archive_changes() || phone::takes(&self.cwd) || !is_virtual(&self.cwd);
        if takes {
            z.push(zone(t, &self.cwd));
        }
        for k in self.visible(size).filter(|_| takes || self.in_this_pc()) {
            let e = &self.entries[self.view[k]];
            let Some(to) = self.takes_drops(e).filter(|_| !dragged.contains(&k)) else {
                continue;
            };
            let mut r = self.tile(k, size);
            if self.desktop {
                // Beside the icon is the desktop.
                let (icon, label) = self.desk.parts(r);
                r = desk::union(icon, label);
            }
            // Only the part inside the list counts.
            let top = r.y.max(t.y);
            let bottom = r.bottom().min(t.bottom());
            if bottom > top {
                z.push(zone(Rect::new(r.x, top, r.w, bottom - top), &to));
            }
        }
        let side = self.side_area(size);
        for (line, r) in self
            .sidebar
            .iter()
            .zip(self.side_rows())
            .filter(|_| !self.desktop)
        {
            let (top, bottom) = (r.y.max(side.y), r.bottom().min(side.bottom()));
            if let SideLine::Place(p) = line
                && bottom > top
            {
                z.push(zone(Rect::new(r.x, top, r.w, bottom - top), &p.path));
            }
        }
        z
    }

    fn draw_status(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let x = self.main_x();
        let y = h - self.foot();
        c.fill_rect(Rect::new(x, y, w - x - M, 1.0), BORDER);
        if let Some(a) = &self.analysis {
            c.text(
                &utf16(&a.status()),
                &self.st.status,
                Rect::new(x + 4.0, y, w - x - M, STATUS_H),
                MUTED,
            );
            return;
        }
        if let Some((note, error)) = &self.note {
            c.text(
                &utf16(note),
                &self.st.status,
                Rect::new(x + 4.0, y, w - x - M, STATUS_H),
                if *error { RED } else { MUTED },
            );
            return;
        }
        if is_options(&self.cwd) {
            return;
        }
        let reading = match (&self.reading, &self.phone) {
            (Some(_), _) => Some("Reading the archive…"),
            (_, Some(_)) => Some("Asking it what is there…"),
            _ if self.place.is_new() => Some("Reading what is there…"),
            _ => None,
        };
        if let Some(t) = reading {
            c.text(
                &utf16(t),
                &self.st.status,
                Rect::new(x + 4.0, y, w - x - M, STATUS_H),
                MUTED,
            );
            return;
        }
        let mut parts = vec![match (&self.deep, self.view.len()) {
            (Some(d), n) if !d.done => format!(
                "Searching subfolders of {}… {n} found",
                folder_label(&d.root)
            ),
            (Some(d), n) => format!(
                "{n} found for \u{201C}{}\u{201D} in {} and its subfolders{}",
                d.query,
                folder_label(&d.root),
                if d.capped { " (the first 5000)" } else { "" }
            ),
            (None, 1) => "1 item".to_string(),
            (None, n) => format!("{n} items"),
        }];
        let searched = self.archive_shown().is_some() || !is_virtual(&self.cwd);
        if self.deep.is_none() && !self.query.trim().is_empty() && searched {
            parts.push("Enter searches subfolders".into());
        }
        if self.marked.len() > 1 {
            let (n, bytes) = self.marked_sum();
            parts.push(if bytes > 0 {
                format!("{n} selected, {}", listing::size_text(bytes))
            } else {
                format!("{n} selected")
            });
        } else if let Some(e) = self.selected_entry() {
            parts.push(match e.size {
                Some(s) => format!("{} selected, {}", e.name, listing::size_text(s)),
                None => format!("{} selected", e.name),
            });
        }
        let places = pc::holds_places(&self.cwd) || groups::name_of(&self.cwd).is_some();
        if self.in_recent() || places || self.elsewhere() {
            // No drive to show free space for.
        } else if self.in_recycle_bin() {
            let bytes = self
                .recycle_bytes
                .unwrap_or_else(|| self.entries.iter().filter_map(|e| e.size).sum());
            parts.push(format!("{} in the Recycle Bin", listing::size_text(bytes)));
        } else if let Some((free, total)) = self.free_space() {
            parts.push(format!(
                "{} free of {}",
                listing::size_text(free),
                listing::size_text(total)
            ));
        }
        c.text(
            &utf16(&parts.join("   ·   ")),
            &self.st.status,
            Rect::new(x + 4.0, y, w - x - M, STATUS_H),
            MUTED,
        );
    }
}

/// Where the parts of an item on the desktop are.
struct DeskItem {
    icon: Rect,
    label: Rect,
    /// What is highlighted when it is selected.
    around: Rect,
    /// Everything that is drawn of it.
    area: Rect,
    selected: bool,
}

struct App {
    model: Model,
    /// What Properties were asked for, in the tests (which never open a window).
    #[cfg(test)]
    asked_properties: Vec<PathBuf>,
    surface: Option<Surface>,
    /// The title bar; none on the desktop.
    caption: Option<Caption>,
    /// The desktop's icons without Explorer ([`Model::over_wallpaper`]).
    layered: Option<LayeredParts>,
    /// What it shows.
    shown: desk::Shown,
    /// What the desktop said last, and whether that something went wrong.
    said: Option<(String, bool)>,
    tracking: bool,
    watch: Option<files::Watch>,
    watching: PathBuf,
    /// The folder that is being read again on a thread, with its hidden items or without.
    fresh: Option<(PathBuf, bool, std::sync::mpsc::Receiver<fresh::Fresh>)>,
    /// Where what was typed leads, being found out on a thread: what was typed, and where.
    going: Option<std::sync::mpsc::Receiver<(String, PathBuf, Option<goto::To>)>>,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    /// What the open context menu is about: an entry, or `None` for the folder itself.
    menu_target: Option<PathBuf>,
    thumbs: Option<thumbs::Thumbs>,
    /// The drives, being read again on a thread.
    drives_rx: Option<std::sync::mpsc::Receiver<Drives>>,
    /// Desktop mode: the names of the icons, being read again.
    /// What can wait until the window is seen has been started.
    settled: bool,
    ops: Option<fileops::Ops>,
    /// Drop target registration and what it shares with this window.
    drop_state: std::rc::Rc<std::cell::RefCell<crow_win32::dragdrop::DropState>>,
    drop_reg: Option<crow_win32::dragdrop::Registration>,
    /// Where the left button went down on an entry (client pixels, entry), for starting a drag.
    press: Option<(i32, i32, usize)>,
    /// What was under the left button when it went down: only that is clicked when it goes up.
    down: Option<Hit>,
    /// The name of what was selected already was clicked: it is to be changed, unless it is
    /// a double click.
    again: Option<PathBuf>,
    /// When the window was last turned to.
    activated: std::time::Instant,
    /// What the mouse is held over with something dragged, and since when.
    held_over: Option<(drag::Held, std::time::Instant)>,
    /// The tab whose menu is open.
    tab_asked: usize,
    /// The edge of a column that is being dragged.
    edge: Option<cols::Dragged>,
    /// What was dropped with the right button, while the user is asked what to do.
    asked: Option<crow_win32::dragdrop::Dropped>,
    /// Where the right button went down on an entry (client pixels, entry).
    right_press: Option<(i32, i32, usize)>,
    /// It covers the whole display: how it was before.
    full: Option<crow_win32::Placement>,
    /// What was selected when the menu of what is beside the files was asked for.
    was_selected: Vec<PathBuf>,
    /// What new shortcuts are to lead to, and the folders they are made in.
    links: (
        std::sync::mpsc::Sender<NewLink>,
        std::sync::mpsc::Receiver<NewLink>,
    ),
    /// The title of a column that is held, and may be taken elsewhere.
    column: Option<cols::Held>,
    /// Where the window is, is kept when it is closed.
    remembers: bool,
    /// Desktop mode: where what is being made or pasted goes (DIPs).
    landing: Option<(f32, f32)>,
    /// Where the mouse is that draws a box.
    band_at: (f32, f32),
    /// A drag out of this window is in progress on its thread.
    dragging: bool,
    /// Where the button went down for the drag, in client pixels.
    drag_from: (i32, i32),
    /// The desktop's icons being dragged, by position.
    dragged: Vec<usize>,
    /// The desktop's own menu, and whether it is to be shown when it has been read.
    desk_menu: desk_menu::DeskMenu,
    desk_menu_wanted: bool,
    /// The wallpapers below the desktop's icons, without Explorer.
    walls: Option<desktop::Walls>,
    /// Desktop mode, being measured.
    measure: Option<measure::Measure>,
    /// Text of the name being changed on the desktop is being selected with the mouse.
    selecting_text: bool,
    /// The first half of a character typed outside the first plane (an emoji).
    half: crow_win32::msg::Halves,
    /// They can only be moved around (the Recycle Bin): the mouse is captured.
    moving: bool,
    /// The kinds of documents "New" makes.
    templates: Vec<sendto::Template>,
    templates_rx: Option<std::sync::mpsc::Receiver<Vec<sendto::Template>>>,
    /// The folders in the menu of a part of the path.
    beside: Vec<PathBuf>,
    /// Folders that are being chosen to copy or move files to.
    sent: (
        std::sync::mpsc::Sender<Sent>,
        std::sync::mpsc::Receiver<Sent>,
    ),
    /// Things being taken out of an archive, where to, and what for.
    after: Vec<(PathBuf, After)>,
    /// Files dropped here that their programs may have deleted by now.
    held: Vec<held::Held>,
    /// Changes in the folder that is shown.
    changes: changes::Changes,
    archive_rx: Option<std::sync::mpsc::Receiver<Result<archive::Index, (PathBuf, String)>>>,
    /// Where the last context menu opened (screen pixels).
    menu_at: (i32, i32),
    /// What Windows and apps have in the menu of files.
    item_menu: item_menu::ItemMenu,
    /// Windows' preview handlers in the preview pane; `Err` when there can be none.
    rich: Option<Result<crow_win32::previewhost::Host, ()>>,
}

/// A window shows all this (or is about to), which can wait for what takes a moment.
static WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The drives there are; network drives that are not connected; phones; and a network drive
/// that was to be connected, with what came of it.
type Drives = (
    Vec<files::Drive>,
    Vec<netdrives::Drive>,
    Vec<String>,
    Option<(PathBuf, Result<(), String>)>,
);

/// Files to be copied, moved or extracted, and where to.
type Sent = (fileops::Op, Vec<PathBuf>, PathBuf);

/// What a new shortcut leads to, and the folder it is made in.
type NewLink = (PathBuf, PathBuf);

/// What happens to files that were taken out of an archive into a folder of ours.
enum After {
    Open,
    Copy,
    Drag,
}

impl App {
    fn new(model: Model, caption: Option<Caption>) -> Self {
        Self {
            model,
            #[cfg(test)]
            asked_properties: Vec::new(),
            surface: None,
            caption,
            layered: None,
            shown: Default::default(),
            said: None,
            tracking: false,
            again: None,
            activated: std::time::Instant::now(),
            full: None,
            was_selected: Vec::new(),
            links: std::sync::mpsc::channel(),
            column: None,
            remembers: false,
            landing: None,
            held_over: None,
            tab_asked: 0,
            edge: None,
            asked: None,
            right_press: None,
            watch: None,
            watching: PathBuf::new(),
            fresh: None,
            going: None,
            menu: None,
            menu_target: None,
            thumbs: None,
            drives_rx: None,
            settled: false,
            ops: None,
            drop_state: std::rc::Rc::new(std::cell::RefCell::new(
                crow_win32::dragdrop::DropState {
                    hold: Some(held::hold),
                    links: true,
                    asks: true,
                    unpack: Some(|| archive::place_to_look().ok()),
                    ..Default::default()
                },
            )),
            drop_reg: None,
            press: None,
            down: None,
            band_at: (0.0, 0.0),
            dragging: false,
            drag_from: (0, 0),
            dragged: Vec::new(),
            walls: None,
            measure: None,
            selecting_text: false,
            half: Default::default(),
            moving: false,
            desk_menu: Default::default(),
            desk_menu_wanted: false,
            after: Vec::new(),
            held: Vec::new(),
            changes: Default::default(),
            archive_rx: None,
            menu_at: (0, 0),
            templates: Vec::new(),
            templates_rx: None,
            beside: Vec::new(),
            sent: std::sync::mpsc::channel(),
            item_menu: Default::default(),
            rich: None,
        }
    }

    fn size(win: Win) -> (f32, f32) {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// Something may have been chosen for another app: says so, and is done.
    fn pick_done(&mut self, win: Win) {
        if let Some(p) = &mut self.model.pick
            && !p.chosen.is_empty()
        {
            pick::print(&std::mem::take(&mut p.chosen));
            win.close();
        }
        win.invalidate();
    }

    fn click_pick(&mut self, win: Win, id: pick::Id) {
        let Some(p) = &mut self.model.pick else {
            return;
        };
        match id {
            pick::Id::Name => p.typing = true,
            pick::Id::Ok => self.model.take_pick(),
            pick::Id::Cancel => win.close(),
            pick::Id::Sure => p.chosen.extend(p.sure.take()),
            pick::Id::No => p.sure = None,
            pick::Id::Filter => {
                let entries =
                    p.filters
                        .iter()
                        .enumerate()
                        .map(|(i, (name, _))| menu::Entry::Rich {
                            id: MI_FILTER + i,
                            glyph: ' ',
                            picture: None,
                            label: name.clone(),
                            checked: i == p.filter,
                            enabled: true,
                        });
                let entries = entries.collect();
                let (x, y) = p.menu_at.get();
                let d = win.dpi();
                let at = win.client_to_screen(dpi::to_px(x, d), dpi::to_px(y, d));
                self.show_menu(win, entries, at, menu::Placement::AtCursor);
            }
        }
        self.pick_done(win);
    }

    /// A key while files are chosen for another app: whether it was for that.
    fn pick_key(&mut self, win: Win, k: u16) -> bool {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        let quiet = self.model.query.is_empty() && self.model.deep.is_none();
        let Some(p) = &mut self.model.pick else {
            return false;
        };
        match k {
            _ if k == VK_ESCAPE.0 && p.sure.is_some() => p.sure = None,
            _ if k == VK_ESCAPE.0 && (quiet || p.typing) => win.close(),
            _ if k == VK_TAB.0 && !ctrl => p.typing = !p.typing,
            _ if k == VK_RETURN.0 && p.sure.is_some() => p.chosen.extend(p.sure.take()),
            _ if k == VK_RETURN.0 && p.typing => self.model.take_pick(),
            // Select all, copy, cut and paste arrive as characters.
            _ if p.typing && ctrl && [0x41, 0x43, 0x56, 0x58].contains(&k) => return true,
            _ if p.typing => {
                let used = p.type_in(|f| f.key(k, ctrl, shift));
                if !used {
                    return false;
                }
            }
            _ => return false,
        }
        self.pick_done(win);
        true
    }

    /// Where the selection can be sent.
    fn send_menu(&self) -> Vec<menu::Entry> {
        let plain = |id, glyph, label: &str| menu::Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let mut out = vec![
            plain(MI_COPY_TO, '\u{E8C8}', "Copy to a folder…"),
            plain(MI_MOVE_TO, '\u{E8DE}', "Move to a folder…"),
            menu::Entry::Separator,
        ];
        let targets = sendto::targets(&self.model.drives).into_iter();
        out.extend(targets.take(30).enumerate().map(|(i, (name, t))| {
            let glyph = match t {
                sendto::Target::Desktop => '\u{E8FC}',
                sendto::Target::Zip => '\u{E7B8}',
                sendto::Target::Folder(p) if p.parent().is_none() => '\u{EDA2}',
                sendto::Target::Folder(_) => '\u{E8B7}',
                sendto::Target::Program(_) => '\u{E7AC}',
            };
            plain(MI_SEND + i, glyph, &name)
        }));
        out
    }

    /// What can be made in a folder.
    fn new_menu(&self) -> Vec<menu::Entry> {
        let plain = |id, glyph, label: &str| menu::Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let mut out = vec![
            plain(MI_NEW_FOLDER, '\u{E8F4}', "Folder"),
            plain(MI_NEW_TEXT, '\u{E8A5}', "Text document"),
            plain(MI_NEW_LINK, '\u{E71B}', "Shortcut…"),
        ];
        let some = self.templates.iter().take(30).enumerate();
        out.extend(some.map(|(i, t)| plain(MI_TEMPLATE + i, '\u{E7C3}', &t.name)));
        out
    }

    /// The folders in `dir`; `next` is the one the path goes on with.
    fn beside_menu(&mut self, dir: &Path, next: &Path) -> Vec<menu::Entry> {
        let mut some: Vec<PathBuf> = listing::read(dir, self.model.show_hidden)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.is_dir)
            .map(|e| e.path)
            .collect();
        some.sort_by(|a, b| {
            let name = |p: &PathBuf| folder_label(p).to_lowercase();
            files::natural(&name(a), &name(b))
        });
        some.truncate(30);
        self.beside = some;
        let one = |(i, p): (usize, &PathBuf)| tick(MI_BESIDE + i, &folder_label(p), p == next);
        self.beside.iter().enumerate().map(one).collect()
    }

    /// Picks from those menus: whether it was one. `path` is what was right-clicked.
    fn on_send_pick(&mut self, win: Win, id: usize) -> bool {
        match id {
            _ if (MI_BESIDE..MI_BESIDE + 30).contains(&id) => {
                if let Some(p) = self.beside.get(id - MI_BESIDE).cloned() {
                    self.navigate(win, |m| m.open_dir(p, true));
                }
            }
            _ if (MI_TEMPLATE..MI_TEMPLATE + 30).contains(&id) => {
                if let Some(t) = self.templates.get(id - MI_TEMPLATE).cloned() {
                    self.model.new_document(&t);
                }
            }
            MI_COPY_TO | MI_MOVE_TO => {
                let items = self.menu_items();
                let op = match id {
                    MI_COPY_TO => files::FileOp::Copy,
                    _ => files::FileOp::Move,
                };
                self.send_somewhere(win, op.into(), items);
            }
            _ if (MI_SEND..MI_SEND + 30).contains(&id) => {
                let items = self.menu_items();
                let t = sendto::targets(&self.model.drives)
                    .into_iter()
                    .nth(id - MI_SEND);
                self.send(win, items, t.map(|t| t.1));
            }
            _ => return false,
        }
        win.invalidate();
        true
    }

    /// Asks for a folder, and does something with files and that.
    fn send_somewhere(&mut self, win: Win, op: fileops::Op, items: Vec<PathBuf>) {
        let first = items.first().cloned().unwrap_or_default();
        let start = match archive::split(&first) {
            Some((file, _)) => file.parent().map(Path::to_path_buf),
            None if is_virtual(&first) => None,
            None => items
                .first()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf),
        };
        let picker = crow_win32::filesapp::Picker {
            title: match op {
                fileops::Op::File(files::FileOp::Copy) => "Copy to this folder".into(),
                fileops::Op::Extract => "Extract to this folder".into(),
                _ => "Move to this folder".into(),
            },
            start,
            ..Default::default()
        };
        let tx = self.sent.0.clone();
        let spawned = std::thread::Builder::new()
            .name("files-send".into())
            .spawn(move || {
                let chosen = crow_win32::filesapp::pick(&picker).unwrap_or_default();
                if let Some(dir) = chosen.into_iter().next()
                    && tx.send((op, items, dir)).is_ok()
                {
                    win.post(SEND, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("not sent: {e}");
        }
    }

    /// An archive that takes a moment to read is read on a thread.
    fn read_archive(&mut self, win: Win) {
        let Some((file, started)) = &mut self.model.reading else {
            return;
        };
        if std::mem::replace(started, true) {
            return;
        }
        let file = file.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.archive_rx = Some(rx);
        let spawned = std::thread::Builder::new()
            .name("files-archive".into())
            .spawn(move || {
                let r = archive::Index::read(&file).map_err(|e| (file, e.words()));
                if tx.send(r).is_ok() {
                    win.post(ARCHIVE_READY, 0, 0);
                }
            });
        if let Err(e) = spawned {
            eprintln!("archive not read: {e}");
        }
    }

    /// A folder of a phone that is to be shown is read on a thread.
    fn read_phone(&mut self, win: Win) {
        if let Some(dir) = self.model.phone_wanted.take() {
            self.model.phone = Some(match pc::is_server(&dir) {
                true => pc::read(win, PHONE_READY, dir),
                false => phone::read(win, PHONE_READY, dir),
            });
        }
    }

    fn archive_ready(&mut self, win: Win) {
        let Some(r) = self.archive_rx.as_ref().and_then(|r| r.try_recv().ok()) else {
            return; // another one is being read now
        };
        self.archive_rx = None;
        self.model.reading = None;
        match r {
            Ok(i) => {
                let name = i.file.clone();
                self.model.archive = Some(i);
                if self.model.cwd.starts_with(&name) {
                    self.model.error = None;
                    self.model.reload();
                }
            }
            Err((file, why)) => {
                if self.model.cwd.starts_with(&file) {
                    self.model.error = Some(format!("Can't open this archive: {why}"));
                }
                self.model.unreadable = Some((file, why));
            }
        }
        win.invalidate();
    }

    /// Takes things out of the archive shown, into a folder of ours.
    fn take_out(&mut self, win: Win, items: Vec<PathBuf>, what: After) {
        let dir = match archive::place_to_look() {
            Ok(d) => d,
            Err(e) => {
                self.model.note = Some((format!("No place to extract it to: {e}"), true));
                win.invalidate();
                return;
            }
        };
        self.after.push((dir.clone(), what));
        self.submit(win, fileops::Op::Extract, items, Some(dir), false);
    }

    /// What was taken out of an archive is there.
    fn taken_out(&mut self, win: Win, what: After, made: Vec<PathBuf>) {
        self.model.note = None;
        match what {
            After::Open => {
                let Some(p) = made.into_iter().next() else {
                    return;
                };
                if opens_here(&p) {
                    self.navigate(win, |m| m.open_dir(p, true));
                    return;
                }
                // What is changed in it would be lost.
                archive::set_read_only(&p, true);
                let opened = match nothing_opens(&p) {
                    true => crow_win32::filesapp::open_with(&p).map_err(|e| e.to_string()),
                    false => crow_win32::shell::open(&p.to_string_lossy())
                        .map_err(|e| e.message().to_string()),
                };
                if let Err(e) = opened {
                    let name = fileops::file_name(&p);
                    self.model.note = Some((format!("Can't open {name}: {e}"), true));
                }
            }
            After::Copy => {
                self.model.note = Some(match crow_win32::clipboard::set_files(win, &made, false) {
                    Ok(()) => ("Copied: paste with Ctrl+V".into(), false),
                    Err(e) => (format!("Can't use the clipboard: {}", e.message()), true),
                });
            }
            After::Drag => {
                if msg::key_down(VK_LBUTTON) {
                    self.drag_out(win, made);
                } else {
                    self.model.note = Some((
                        "It took a moment to get ready: drag it again, or copy it".into(),
                        false,
                    ));
                }
            }
        }
        win.invalidate();
    }

    /// The menu of something on a phone, or of a folder there.
    fn phone_menu(&self, win: Win, target: Option<&Path>) -> Vec<menu::Entry> {
        let item = |id, glyph, label: &str| menu::Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let mut v = Vec::new();
        if target.is_some() {
            v.push(item(MI_OPEN, '\u{E8E5}', "Open"));
            if phone::takes(&self.model.cwd) {
                v.push(item(MI_EXTRACT_TO, '\u{E8C8}', "Copy to a folder…"));
                v.push(item(MI_COPY, '\u{E8C8}', "Copy"));
            }
            return v;
        }
        let some = crow_win32::clipboard::get_files(win).is_some();
        if some && phone::takes(&self.model.cwd) {
            v.push(item(MI_PASTE, '\u{E77F}', "Paste"));
        }
        v.push(item(MI_REFRESH, '\u{E72C}', "Refresh"));
        v
    }

    /// The menu of something in an archive, or of the archive itself.
    fn archive_menu(&self, win: Win, file: &Path, target: Option<&Path>) -> Vec<menu::Entry> {
        use menu::Entry::Separator;
        let item = |id, glyph, label: &str, danger| menu::Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger,
        };
        let can = archive::can_change(file);
        let mut v = Vec::new();
        if target.is_some() {
            v.push(item(MI_OPEN, '\u{E8E5}', "Open", false));
            v.push(item(
                MI_EXTRACT_TO,
                '\u{E8B7}',
                "Extract to a folder…",
                false,
            ));
            v.push(item(MI_COPY, '\u{E8C8}', "Copy", false));
            v.push(Separator);
        }
        v.push(item(MI_EXTRACT, '\u{E8B7}', "Extract all", false));
        if target.is_none() {
            v.push(item(MI_EXTRACT_TO, '\u{E8DE}', "Extract all to…", false));
            if can && crow_win32::clipboard::get_files(win).is_some() {
                v.push(item(MI_PASTE, '\u{E77F}', "Paste", false));
            }
            v.push(item(MI_REFRESH, '\u{E72C}', "Refresh", false));
        }
        v.push(item(MI_COPY_PATH, '\u{E71B}', "Copy path", false));
        if target.is_some() && can {
            v.push(Separator);
            v.push(item(MI_RENAME, '\u{E8AC}', "Rename", false));
            v.push(item(MI_DELETE, '\u{E74D}', "Delete from the archive", true));
        }
        v
    }

    fn keep_groups(&mut self, all: &[groups::Group]) {
        if let Err(e) = groups::save(all) {
            self.model.note = Some((format!("Couldn't save the groups: {e}"), true));
        }
        let scroll = self.model.side_scroll;
        self.model.build_sidebar();
        self.model.side_scroll = scroll;
    }

    /// What a menu was about: the selection, if what was right-clicked is in it.
    fn menu_items(&self) -> Vec<PathBuf> {
        let items = self.model.selection();
        match &self.menu_target {
            Some(p) if !items.contains(p) => vec![p.clone()],
            _ => items,
        }
    }

    fn send(&mut self, win: Win, items: Vec<PathBuf>, to: Option<sendto::Target>) {
        match to {
            Some(sendto::Target::Desktop) => {
                self.model.note = Some(match sendto::to_desktop(&items) {
                    Ok(1) => ("There is a shortcut on the desktop".into(), false),
                    Ok(n) => (format!("There are {n} shortcuts on the desktop"), false),
                    Err(e) => (format!("Can't make a shortcut: {e}"), true),
                });
            }
            Some(sendto::Target::Zip) => {
                let dest = self.model.cwd.clone();
                self.submit(win, fileops::Op::Compress, items, Some(dest), true);
            }
            Some(sendto::Target::Folder(dir)) => {
                self.submit(win, files::FileOp::Copy, items, Some(dir), true);
            }
            Some(sendto::Target::Program(exe)) => {
                let all = items.iter().map(|p| format!("\"{}\"", p.display()));
                let args = all.collect::<Vec<_>>().join(" ");
                if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), &args) {
                    let t = format!("Can't open {}: {}", exe.display(), e.message());
                    self.model.note = Some((t, true));
                }
            }
            None => {}
        }
    }

    /// The menu of ways to show a folder.
    fn view_menu(&self) -> Vec<menu::Entry> {
        let m = &self.model;
        let mut out: Vec<menu::Entry> = ViewMode::ALL
            .iter()
            .enumerate()
            .map(|(i, v)| tick(MI_MODE + i, v.title(), *v == m.mode))
            .collect();
        out.push(menu::Entry::Separator);
        out.extend(self.order_menus());
        out.push(menu::Entry::Separator);
        out.push(menu::Entry::Item {
            id: MI_OPTIONS,
            glyph: '\u{E713}',
            label: "Folder options".into(),
            danger: false,
        });
        out
    }

    /// Sorting and grouping.
    fn order_menus(&self) -> Vec<menu::Entry> {
        let m = &self.model;
        let mut by: Vec<menu::Entry> = [Sort::Name]
            .into_iter()
            .chain(Sort::COLUMNS)
            .enumerate()
            .map(|(i, s)| tick(MI_SORT + i, s.title(), s == m.sort))
            .collect();
        by.push(menu::Entry::Separator);
        by.push(tick(MI_SORT + 20, "The other way around", m.descending));
        let groups = options::Group::ALL
            .iter()
            .enumerate()
            .map(|(i, (g, t))| tick(MI_GROUP + i, t, *g == m.options.group))
            .collect();
        let sub = |glyph, label: &str, entries| menu::Entry::Sub {
            glyph,
            picture: None,
            label: label.into(),
            entries,
        };
        vec![
            sub('\u{E8CB}', "Sort by", by),
            sub('\u{F168}', "Group by", groups),
        ]
    }

    /// The columns there are.
    fn column_menu(&self) -> Vec<menu::Entry> {
        let mut out = vec![menu::Entry::Header("Columns".into())];
        let on = &self.model.options.columns;
        out.extend(
            Sort::COLUMNS
                .iter()
                .enumerate()
                .map(|(i, c)| tick(MI_COLUMN + i, c.title(), on.contains(c))),
        );
        out
    }

    /// Picks from those menus: whether it was one.
    fn on_view_pick(&mut self, win: Win, id: usize) -> bool {
        let m = &mut self.model;
        match id {
            MI_OPTIONS => self.navigate(win, |m| m.open_dir(OPTIONS.into(), true)),
            _ if (MI_MODE..MI_MODE + 7).contains(&id) => m.set_view(ViewMode::ALL[id - MI_MODE]),
            _ if id == MI_SORT + 20 => {
                m.descending = !m.descending;
                m.keep_look();
                m.view_again();
            }
            MI_SORT => m.sort_by(Sort::Name),
            _ if (MI_SORT..MI_SORT + 10).contains(&id) => {
                m.sort_by(Sort::COLUMNS[id - MI_SORT - 1]);
            }
            _ if (MI_GROUP..MI_GROUP + 5).contains(&id) => {
                m.options.group = options::Group::ALL[id - MI_GROUP].0;
                m.save_options();
            }
            _ if (MI_COLUMN..MI_COLUMN + 9).contains(&id) => {
                let c = Sort::COLUMNS[id - MI_COLUMN];
                let on = &mut m.options.columns;
                match on.iter().position(|x| *x == c) {
                    Some(i) => {
                        on.remove(i);
                    }
                    None => on.push(c),
                }
                m.save_options();
            }
            _ => return false,
        }
        win.invalidate();
        true
    }

    /// Shows a menu whose picks come back to this window.
    fn show_menu(
        &self,
        win: Win,
        entries: Vec<menu::Entry>,
        at: (i32, i32),
        placement: menu::Placement,
    ) {
        if let Some((w, _, mailbox)) = &self.menu {
            *mailbox.borrow_mut() = Some(menu::Request {
                entries,
                at,
                placement,
                reply_to: win,
            });
            w.win().post(menu::SHOW, 0, 0);
        }
    }

    fn paint(&mut self, win: Win) {
        if !self.settled {
            win.post(SETTLE, 0, 0);
        }
        self.read_archive(win);
        self.read_phone(win);
        self.read_place(win);
        self.read_tree(win);
        if self.model.icons_off {
            // Of one that isn't seen the name isn't changed.
            self.model.rename = None;
        }
        if self.model.desktop {
            self.say(win);
        }
        if let Some(p) = &self.model.pick
            && p.seen.as_deref() != self.model.selected_entry().map(|e| e.path.as_path())
        {
            let now = self.model.selected_entry().map(|e| e.path.clone());
            if let Some(p) = &mut self.model.pick {
                p.selected(now.as_deref());
                p.seen = now;
            }
        }
        let size = Self::size(win);
        if std::mem::take(&mut self.model.into_view)
            && let Some(k) = self.model.selected
        {
            self.model.scroll_to(k, size);
        }
        self.model.scroll = self.model.scroll.clamp(0.0, self.model.max_scroll(size));
        self.model.want_facts(size);
        if !self
            .model
            .ensure_icons(size, win.dpi(), Duration::from_millis(8))
        {
            win.post(MORE_ICONS, 0, 0); // after this frame
        }
        let recheck = std::mem::take(&mut self.model.recheck);
        if let Some(t) = &self.thumbs {
            for (key, path) in recheck {
                t.request_icon(key, path, self.model.icon_px);
            }
        }
        {
            let mut st = self.drop_state.borrow_mut();
            let dragged: &[usize] = match self.dragging {
                true => &self.dragged,
                false => &[],
            };
            st.zones = self.model.drop_zones(size, win.dpi(), dragged);
            self.model.drop_hover = st.hover.clone();
        }
        self.model.update_fields();
        if let (Some((key, path)), Some(t)) = (self.model.update_preview(win.dpi()), &self.thumbs) {
            t.request_keyed(
                key,
                path,
                dpi::to_px(preview::THUMB, win.dpi()).max(64) as u32,
            );
        }
        self.rich_preview(win, size);
        if let (Some(t), false) = (&self.thumbs, self.model.elsewhere()) {
            let size_dips = if self.model.desktop {
                self.model.desk.icon
            } else {
                self.model.mode.thumb()
            };
            let px = dpi::to_px(size_dips, win.dpi()).max(32) as u32;
            if px != self.model.thumb_px {
                self.model.thumbs.clear();
                self.model.pending.clear();
                self.model.thumb_px = px;
            }
            self.model.drop_far_thumbs(size);
            let wanted = self.model.wanted_thumbs(size);
            self.model.pending.extend(wanted.iter().cloned());
            if self.model.desktop {
                wanted.into_iter().for_each(|p| t.request(p, px, false));
            } else {
                t.request_first(wanted, px, self.model.options.icons_only);
            }
        }
        if self.model.over_wallpaper {
            win.paint(|| ());
            let Some(rect) = win.hwnd().rect() else {
                return;
            };
            let App { model, layered, .. } = self;
            let layered = layered.get_or_insert_with(|| LayeredParts::new(win));
            let started = std::time::Instant::now();
            let now = model.desk_shown();
            let parts = if layered.shows(rect, win.dpi()) {
                now.changed_from(&self.shown)
            } else {
                now.everything()
            };
            // Almost nothing where there is no icon, but not quite: a click on it is the
            // desktop's.
            let drawn = layered.draw(&model.renderer, rect, win.dpi(), 1, &parts, |c, part| {
                model.draw_desktop(c, Some(part))
            });
            if std::env::var_os("CROWSHELL_DEBUG").is_some() {
                eprintln!("desktop drawn in {:?}: {parts:?}", started.elapsed());
            }
            match drawn {
                Ok(Frame::DeviceLost) => win.invalidate(),
                Ok(_) => {
                    if parts.len() > 8 {
                        model.put_icons_away();
                    } else if !parts.is_empty() {
                        win.set_timer(TIMER_PUT_AWAY, PUT_AWAY_MS);
                    }
                    self.shown = now;
                    static ICONS: trace::Once = trace::Once::new();
                    ICONS.mark("icons drawn");
                    static ALL: trace::Once = trace::Once::new();
                    if !self.model.thumbs.is_empty() && self.model.pending.is_empty() {
                        ALL.mark("every icon there");
                    }
                }
                Err(e) => eprintln!("draw failed: {e}"),
            }
            if let Some(m) = &mut self.measure {
                m.drawn(win, started.elapsed());
            }
            return;
        }
        let App {
            model,
            surface,
            caption,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let r = win.paint(|| {
            surface.draw(&model.renderer, |c| {
                model.draw(c);
                if let Some(t) = caption {
                    t.draw(c, win);
                }
            })
        });
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    /// The mouse is over something else.
    fn hover_over(&mut self, win: Win, hit: Option<Hit>) {
        if hit != self.model.hover {
            self.model.set_hover(hit);
            win.invalidate();
        }
    }

    /// Analyzes the current folder (disk usage mode).
    fn start_analysis(&mut self, win: Win) {
        let root = self.model.cwd.clone();
        match analyze_view::Analysis::start(root, win, ANALYZE_PROGRESS, &self.model.renderer) {
            Ok(a) => self.model.analysis = Some(a),
            Err(e) => {
                self.model.disk_mode = false;
                self.model.note = Some((e.to_string(), true));
            }
        }
    }

    /// A place of the sidebar is opened (one that is not connected is connected first).
    fn open_side(&mut self, win: Win, i: usize) {
        let Some(path) = self.model.place_path(i).cloned() else {
            return;
        };
        if let Some(d) = self.model.offline_at(&path).cloned() {
            let t = format!("Connecting {} to {}…", d.letter, d.folder);
            self.model.note = Some((t, false));
            self.read_drives(win, Some(d));
            win.invalidate();
        } else {
            self.navigate(win, |m| m.open_dir(path, true));
        }
    }

    fn navigate(&mut self, win: Win, f: impl FnOnce(&mut Model)) {
        self.model.path_edit = None;
        f(&mut self.model);
        self.model.leave_if_gone();
        self.tree_follows(win);
        if let Some(p) = self.model.look_inside.take() {
            self.take_out(win, vec![p], After::Open);
        }
        let inside = self.model.elsewhere();
        // In disk usage mode every folder opened is analyzed.
        let inside = inside || pc::holds_places(&self.model.cwd);
        if self.model.disk_mode && self.model.analysis.is_none() && !inside {
            self.start_analysis(win);
        }
        win.set_title(&self.window_title());
        self.rewatch(win);
        win.invalidate();
    }

    fn start_path_edit(&mut self) {
        let path = self.model.cwd.to_string_lossy().into_owned();
        self.model.path_edit = Some(pathbar::PathEdit::new(path));
        self.model.typed.load();
    }

    /// A key while the path bar is being edited.
    fn path_key(&mut self, win: Win, k: u16) {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        let Some(e) = self.model.path_edit.as_mut() else {
            return;
        };
        let typed = &mut self.model.typed;
        // What changes the text closes the list of what was typed before.
        if k == VK_BACK.0 || k == 0x2E || ctrl && [0x56, 0x58].contains(&k) {
            typed.at = None;
        }
        match k {
            _ if k == VK_RETURN.0 => {
                let text = e.text.clone();
                return self.go_to_typed(win, &text);
            }
            _ if k == VK_DOWN.0 || k == VK_UP.0 => {
                if let Some(t) = typed.step(k == VK_DOWN.0, &e.text) {
                    *e = pathbar::PathEdit::new(t);
                }
            }
            _ if k == VK_TAB.0 => e.go(e.text.len(), false),
            _ if k == VK_ESCAPE.0 => match typed.close() {
                Some(before) => *e = pathbar::PathEdit::new(before),
                None => self.model.path_edit = None,
            },
            _ if k == VK_LEFT.0 && ctrl => e.word_left(shift),
            _ if k == VK_RIGHT.0 && ctrl => e.word_right(shift),
            _ if k == VK_LEFT.0 => e.left(shift),
            _ if k == VK_RIGHT.0 => e.right(shift),
            _ if k == VK_HOME.0 => e.home(shift),
            _ if k == VK_END.0 => e.end(shift),
            _ if k == VK_BACK.0 => e.backspace(),
            0x2E => e.delete(),
            0x41 if ctrl => e.select_all(),
            0x43 | 0x58 if ctrl => {
                let _ = crow_win32::clipboard::set_text(win, e.copied());
                if k == 0x58 {
                    e.cut();
                }
            }
            0x56 if ctrl => {
                if let Some(t) = crow_win32::clipboard::get_text(win) {
                    e.insert(&pathbar::clean_paste(&t));
                }
            }
            _ => return,
        }
        win.invalidate();
    }

    /// Watches the current folder (and stops watching the previous one).
    fn rewatch(&mut self, win: Win) {
        if self.watching == self.model.cwd && self.watch.is_some() {
            return;
        }
        if is_virtual(&self.model.cwd) {
            self.watch = None;
            self.watching = self.model.cwd.clone();
            return;
        }
        self.watch = None;
        self.watching = self.model.cwd.clone();
        if self.model.reads_far(&self.model.cwd) {
            // Started where it is read (`places`): a share that is gone keeps whoever asks
            // waiting.
            return;
        }
        match files::Watch::start(&self.model.cwd, win, FOLDER_CHANGED) {
            Ok(w) => self.watch = Some(w),
            Err(e) => eprintln!("not watching {}: {e}", self.model.cwd.display()),
        }
    }

    /// Devices came or went: the drives are read again (on a thread: one that is not ready
    /// takes its time), and the desktop's icons that may be on one.
    fn devices_changed(&mut self, win: Win) {
        if self.model.desktop {
            self.model.reload();
            self.refresh_shortcuts(win);
            win.invalidate();
            return;
        }
        self.read_drives(win, None);
    }

    /// Keeps icons and type names for the next window, if there are new ones. `now` when the
    /// process is about to end.
    fn keep_files(&mut self, now: bool) {
        if !self.model.icons_new {
            return;
        }
        let px = self.model.icon_px.to_string();
        let (icons, types) = (self.model.icons_to_keep(), self.model.types_to_keep());
        let keep = move || {
            kept::keep_items(KEPT_FILE_ICONS, &px, &icons);
            kept::keep_items(KEPT_TYPES, "", &types);
        };
        if now {
            keep();
        } else {
            let _ = std::thread::Builder::new().spawn(keep);
        }
    }

    /// Desktop mode: the icons and names that were kept may be others by now.
    fn look_again(&mut self, win: Win) {
        let Some(t) = &self.thumbs else { return };
        let px = dpi::to_px(self.model.desk.icon, win.dpi()).max(32) as u32;
        for e in self.model.entries.iter() {
            let path = e.path.to_string_lossy().into_owned();
            if self.model.thumbs.contains_key(&path) && self.model.pending.insert(path.clone()) {
                t.request(path, px, false);
            }
        }
    }

    /// Reads the drives on a thread, after connecting one again.
    fn read_drives(&mut self, win: Win, connect: Option<netdrives::Drive>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("drives".into())
            .spawn(move || {
                let done = connect.map(|d| {
                    let r = netdrives::again(&d).map_err(|e| e.message().to_string());
                    (PathBuf::from(format!("{}\\", d.letter)), r)
                });
                let phones = phone::all().into_iter().map(|p| p.0).collect();
                let found = (files::drives(), netdrives::offline(), phones, done);
                if tx.send(found).is_ok() {
                    win.post(DRIVES_READY, 0, 0);
                }
            });
        match spawned {
            Ok(_) => self.drives_rx = Some(rx),
            Err(e) => eprintln!("drives not read: {e}"),
        }
    }

    /// Desktop mode: asks for the icons of shortcuts again, whose targets may have come or
    /// gone. The ones there are stay until then.
    fn refresh_shortcuts(&mut self, win: Win) {
        let Some(t) = &self.thumbs else { return };
        let px = dpi::to_px(self.model.desk.icon, win.dpi()).max(32) as u32;
        for e in self.model.entries.iter() {
            let path = e.path.to_string_lossy().into_owned();
            let ours = desk::is_special(&e.path) || matches!(e.ext().as_str(), "lnk" | "url");
            if ours && self.model.thumbs.contains_key(&path) {
                self.model.pending.insert(path.clone());
                t.request(path, px, false);
            }
        }
    }

    /// The menu of the desktop itself, at `menu_at`.
    fn show_desk_menu(&mut self, win: Win) {
        if !self.desk_menu.ready() {
            self.desk_menu_wanted = true;
            self.desk_menu.start(win, DESK_MENU);
            return;
        }
        let ids = desk_menu::Ids {
            new_folder: MI_NEW_FOLDER,
            new_text: MI_NEW_TEXT,
            new_link: MI_NEW_LINK,
            paste: MI_PASTE,
            undo: MI_UNDO,
            refresh: MI_REFRESH,
            terminal: MI_TERMINAL,
            display: MI_DISPLAY,
            personalize: MI_PERSONALIZE,
            gadgets: MI_GADGETS,
        };
        let entries = self.desk_menu.entries(
            &self.model.renderer,
            &ids,
            &desk_menu::Now {
                icon: self.model.desk.icon as i32,
                icons: !self.model.icons_off,
                auto: self.model.desk.auto,
                can_paste: crow_win32::clipboard::get_files(win).is_some(),
                can_undo: !self.model.undo.is_empty(),
            },
        );
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at: self.menu_at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        self.menu_target = None;
        w.win().post(menu::SHOW, 0, 0);
    }

    /// The menu of an item, or of what is shown, at a point of the window (pixels).
    fn open_menu(&mut self, win: Win, (x, y): (i32, i32), target: Option<PathBuf>) {
        if self.model.desktop && target.is_none() {
            self.menu_at = win.client_to_screen(x, y);
            self.show_desk_menu(win);
            return;
        }
        if let Some(p) = target
            .as_ref()
            .filter(|_| pc::holds_places(&self.model.cwd))
        {
            let p = p.clone();
            return self.open_side_menu(win, (x, y), p);
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        use menu::Entry::{Item, Separator};
        let item = |id, glyph, label: &str, danger| Item {
            id,
            glyph,
            label: label.into(),
            danger,
        };
        let in_bin = self.model.in_recycle_bin();
        let in_recent = self.model.in_recent();
        let archive = self.model.archive_shown().map(Path::to_path_buf);
        // What Windows and apps have for it, in the menu at once.
        let plain = !in_bin && !in_recent && archive.is_none() && !self.model.on_phone();
        let mut shell = Vec::new();
        let (mut open_with, mut late) = (None, false);
        if let Some(p) = target.as_ref().filter(|p| plain && !desk::is_special(p)) {
            let items = self.model.selection();
            let items = match items.contains(p) {
                true => items,
                false => vec![p.clone()],
            };
            let desktop = self.model.desktop;
            match self.item_menu.read(win, SHELL_MENU_READY, items, desktop) {
                Some(read) => {
                    let r = &self.model.renderer;
                    self.item_menu.add(r, read, &mut shell);
                    open_with = self.item_menu.open_with(r, MI_OPEN_WITH);
                }
                None => late = true,
            }
        }
        let entries = match &target {
            t if let Some(file) = &archive => self.archive_menu(win, file, t.as_deref()),
            t if self.model.on_phone() => self.phone_menu(win, t.as_deref()),
            Some(p) if in_recent => vec![
                item(
                    MI_OPEN,
                    '\u{E8E5}',
                    if p.is_dir() {
                        "Open"
                    } else {
                        "Open with default app"
                    },
                    false,
                ),
                item(MI_LOCATION, '\u{E838}', "Open file location", false),
                item(MI_COPY, '\u{E8C8}', "Copy", false),
                item(MI_COPY_PATH, '\u{E71B}', "Copy path", false),
                item(MI_PROPERTIES, '\u{E946}', "Properties", false),
                Separator,
                item(MI_FORGET, '\u{E711}', "Remove from Recent", false),
            ],
            None if self.model.in_this_pc() => vec![
                item(MI_NETWORK_DRIVES, '\u{E8CE}', "Network drives…", false),
                item(MI_REFRESH, '\u{E72C}', "Refresh", false),
            ],
            None if in_recent || pc::holds_places(&self.model.cwd) => {
                vec![item(MI_REFRESH, '\u{E72C}', "Refresh", false)]
            }
            Some(_) if in_bin => vec![
                item(MI_RESTORE, '\u{E777}', "Restore", false),
                Separator,
                item(MI_PURGE, '\u{E74D}', "Delete permanently", true),
            ],
            None if in_bin => vec![
                item(MI_RESTORE_ALL, '\u{E777}', "Restore all items", false),
                item(MI_REFRESH, '\u{E72C}', "Refresh", false),
                Separator,
                item(MI_EMPTY, '\u{E74D}', "Empty Recycle Bin", true),
            ],
            Some(p) if desk::is_special(p) => {
                let mut v = vec![item(MI_OPEN, '\u{E8E5}', "Open", false)];
                if desk::is_recycle_bin(p) {
                    v.push(Separator);
                    v.push(item(MI_EMPTY, '\u{E74D}', "Empty Recycle Bin", true));
                }
                v
            }
            Some(p) => {
                let is_dir = p.is_dir();
                let mut v = vec![
                    item(
                        MI_OPEN,
                        '\u{E8E5}',
                        if is_dir {
                            "Open"
                        } else {
                            "Open with default app"
                        },
                        false,
                    ),
                    if is_dir && self.model.is_pinned(p) {
                        item(MI_UNPIN, '\u{E77A}', "Unpin from sidebar", false)
                    } else if is_dir {
                        item(MI_PIN, '\u{E718}', "Pin to sidebar", false)
                    } else {
                        open_with
                            .take()
                            .unwrap_or_else(|| item(MI_OPEN_WITH, '\u{E7AC}', "Open with…", false))
                    },
                    item(MI_TERMINAL, '\u{E756}', "Open in Terminal", false),
                    Separator,
                    item(MI_CUT, '\u{E8C6}', "Cut", false),
                    item(MI_COPY, '\u{E8C8}', "Copy", false),
                    item(MI_RENAME, '\u{E8AC}', "Rename", false),
                    if !is_dir && archive::is_archive(p) {
                        item(MI_EXTRACT, '\u{E8B7}', "Extract all", false)
                    } else {
                        item(MI_COMPRESS, '\u{E7B8}', "Compress to ZIP file", false)
                    },
                    menu::Entry::Sub {
                        glyph: '\u{E724}',
                        picture: None,
                        label: "Send to".into(),
                        entries: self.send_menu(),
                    },
                    item(MI_COPY_PATH, '\u{E71B}', "Copy path", false),
                    item(MI_PROPERTIES, '\u{E946}', "Properties", false),
                    Separator,
                    item(MI_DELETE, '\u{E74D}', "Delete (to Recycle Bin)", true),
                ];
                let at = |v: &[menu::Entry], want: usize| {
                    v.iter()
                        .position(|e| matches!(e, menu::Entry::Item { id, .. } if *id == want))
                };
                if late {
                    // What came too late for this menu.
                    let props = at(&v, MI_PROPERTIES).map_or(v.len(), |i| i + 1);
                    v.insert(props, item(MI_MORE, '\u{E712}', "More options", false));
                }
                let copied = v.iter().position(|e| {
                    matches!(
                        e,
                        menu::Entry::Item {
                            id: MI_COPY_PATH,
                            ..
                        }
                    )
                });
                v.insert(
                    copied.unwrap_or(v.len()),
                    item(MI_SHORTCUT, '\u{E71B}', "Create shortcut", false),
                );
                if !is_dir && acts::can_run_as(p) {
                    v.insert(1, item(MI_ADMIN, '\u{E7EF}', "Run as administrator", false));
                }
                if is_dir {
                    if !self.model.desktop {
                        v.insert(
                            1,
                            item(MI_NEW_WINDOW, '\u{E8A7}', "Open in new window", false),
                        );
                        v.insert(2, item(MI_NEW_TAB, '\u{E8A7}', "Open in new tab", false));
                    }
                    let mut some: Vec<menu::Entry> = groups::load()
                        .iter()
                        .take(20)
                        .enumerate()
                        .map(|(i, g)| item(MI_JOIN + i, '\u{E8F1}', &g.name, false))
                        .collect();
                    some.push(item(MI_JOIN + 20, '\u{E710}', "A new group", false));
                    let group = menu::Entry::Sub {
                        glyph: '\u{E8F1}',
                        picture: None,
                        label: "Add to group".into(),
                        entries: some,
                    };
                    v.insert(if self.model.desktop { 2 } else { 4 }, group);
                } else if archive::is_archive(p) {
                    let at = v.iter().position(
                        |e| matches!(e, menu::Entry::Item { id, .. } if *id == MI_EXTRACT),
                    );
                    let mut more = vec![
                        item(MI_EXTRACT_HERE, '\u{E8B7}', "Into this folder", false),
                        item(MI_EXTRACT_TO, '\u{E8DE}', "Into another folder…", false),
                    ];
                    if !opens_here(p) {
                        more.push(item(MI_INSIDE, '\u{E838}', "Show what is in it", false));
                    }
                    let more = menu::Entry::Sub {
                        glyph: '\u{E8B7}',
                        picture: None,
                        label: "Extract".into(),
                        entries: more,
                    };
                    v.insert(at.map_or(0, |i| i + 1), more);
                } else if preview::is_image(p) {
                    v.insert(1, item(MI_VIEW, '\u{E91B}', "View in Photos", false));
                }
                if self.model.deep.is_some() {
                    v.insert(
                        1,
                        item(MI_LOCATION, '\u{E838}', "Open file location", false),
                    );
                }
                if preview::prints(p) {
                    let path = at(&v, MI_COPY_PATH).unwrap_or(v.len());
                    v.insert(path, item(MI_PRINT, '\u{E749}', "Print", false));
                }
                // Before Cut and the line above it.
                let cut = at(&v, MI_CUT).map_or(v.len(), |i| i.saturating_sub(1));
                v.splice(cut..cut, std::mem::take(&mut shell));
                v
            }
            None => vec![
                menu::Entry::Sub {
                    glyph: '\u{E8A9}',
                    picture: None,
                    label: "View".into(),
                    entries: self.view_menu(),
                },
                Separator,
                item(
                    MI_HIDDEN,
                    '\u{E7B3}',
                    if self.model.show_hidden {
                        "Hide hidden items"
                    } else {
                        "Show hidden items"
                    },
                    false,
                ),
                menu::Entry::Sub {
                    glyph: '\u{E710}',
                    picture: None,
                    label: "New".into(),
                    entries: self.new_menu(),
                },
                item(MI_PASTE, '\u{E77F}', "Paste", false),
                menu::Entry::Rich {
                    id: MI_PASTE_SHORTCUT,
                    glyph: '\u{E71B}',
                    picture: None,
                    label: "Paste shortcut".into(),
                    checked: false,
                    enabled: !is_virtual(&self.model.cwd)
                        && crow_win32::clipboard::get_files(win).is_some(),
                },
                match self.model.undo.last() {
                    Some(u) => item(MI_UNDO, '\u{E7A7}', &u.name(), false),
                    None => menu::Entry::Rich {
                        id: MI_UNDO,
                        glyph: '\u{E7A7}',
                        picture: None,
                        label: "Undo".into(),
                        checked: false,
                        enabled: false,
                    },
                },
                menu::Entry::Sub {
                    glyph: '\u{E8B3}',
                    picture: None,
                    label: "Select".into(),
                    entries: vec![
                        item(MI_SELECT_ALL, '\u{E8B3}', "Select all", false),
                        item(MI_SELECT_NONE, '\u{E8E6}', "Select none", false),
                        item(MI_INVERT, '\u{E8AB}', "Invert selection", false),
                    ],
                },
                item(MI_REFRESH, '\u{E72C}', "Refresh", false),
                item(MI_TERMINAL, '\u{E756}', "Open in Terminal", false),
                Separator,
                item(MI_COPY_PATH, '\u{E8C8}', "Copy folder path", false),
                item(MI_PROPERTIES, '\u{E946}', "Folder properties", false),
            ],
        };
        self.menu_at = win.client_to_screen(x, y);
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at: self.menu_at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        self.menu_target = target;
        w.win().post(menu::SHOW, 0, 0);
    }

    /// Recycles the selection (or deletes it for good after Windows asks, with Shift).
    /// The menu of a sidebar place: open it, in a new tab, pin or unpin it.
    fn open_side_menu(&mut self, win: Win, (x, y): (i32, i32), path: PathBuf) {
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        use menu::Entry::{Item, Separator};
        let item = |id, glyph, label: &str| Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let pinned = self.model.is_pinned(&path);
        let eject = drive_letter(&path).filter(|c| crow_win32::diskimage::can_eject(*c));
        let mut entries = vec![
            item(MI_OPEN, '\u{E8E5}', "Open"),
            item(MI_NEW_TAB, '\u{E8A7}', "Open in new tab"),
            item(MI_TERMINAL, '\u{E756}', "Open in Terminal"),
            Separator,
            if pinned {
                item(MI_UNPIN, '\u{E77A}', "Unpin from sidebar")
            } else {
                item(MI_PIN, '\u{E718}', "Pin to sidebar")
            },
            item(MI_PROPERTIES, '\u{E946}', "Properties"),
        ];
        if eject.is_some() {
            entries.insert(3, item(MI_EJECT, '\u{F847}', "Eject"));
        }
        if is_recycle_bin(&path) {
            entries.truncate(2);
            entries.extend([
                Separator,
                Item {
                    id: MI_EMPTY,
                    glyph: '\u{E74D}',
                    label: "Empty Recycle Bin".into(),
                    danger: true,
                },
            ]);
        } else if is_virtual(&path) && !archive::inside(&path) {
            // No folder: nothing to pin, no terminal there.
            entries.truncate(2);
        }
        self.menu_at = win.client_to_screen(x, y);
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at: self.menu_at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        self.menu_target = Some(path);
        w.win().post(menu::SHOW, 0, 0);
    }

    fn delete_selected(&mut self, win: Win, permanently: bool) {
        let items = self.model.selection();
        self.delete(win, items, permanently);
    }

    fn delete(&mut self, win: Win, items: Vec<PathBuf>, permanently: bool) {
        if items.is_empty() {
            return;
        }
        if self.model.in_recycle_bin() {
            self.submit(win, fileops::Op::Purge, items, None, false);
            return;
        }
        if self.model.in_recent() {
            // In Recent, Delete forgets the entry; the file itself stays.
            self.forget(win, &items);
            return;
        }
        if self.model.on_phone() {
            let t = "Files can only be deleted on the phone itself";
            self.model.note = Some((t.into(), false));
            win.invalidate();
            return;
        }
        if self.model.archive_shown().is_some() {
            if self.model.archive_changes() {
                self.submit(win, fileops::Op::TakeOut, items, None, false);
            } else {
                let t = "Things can only be deleted from ZIP files";
                self.model.note = Some((t.into(), false));
                win.invalidate();
            }
            return;
        }
        let op = if permanently {
            files::FileOp::Delete
        } else {
            files::FileOp::Recycle
        };
        self.submit(win, op, items, None, true);
    }

    fn submit(
        &mut self,
        win: Win,
        op: impl Into<fileops::Op>,
        items: Vec<PathBuf>,
        dest: Option<PathBuf>,
        record: bool,
    ) {
        let op = op.into();
        if matches!(
            op,
            fileops::Op::File(files::FileOp::Move | files::FileOp::Recycle | files::FileOp::Delete)
                | fileops::Op::Purge
                | fileops::Op::RenameIn
        ) {
            self.let_go_of(&items);
        }
        let Some(ops) = self.ops.as_mut() else {
            self.model.note = Some(("File operations are unavailable".into(), true));
            return;
        };
        let what = match items.len() {
            0 => "everything".to_string(),
            1 => self
                .model
                .entries
                .iter()
                .find(|e| e.path == items[0])
                .map(|e| e.name.clone())
                .unwrap_or_else(|| fileops::file_name(&items[0])),
            n => format!("{n} items"),
        };
        let verb = match op {
            fileops::Op::File(files::FileOp::Copy) => "Copying",
            fileops::Op::File(files::FileOp::Move) => "Moving",
            fileops::Op::File(files::FileOp::Recycle) => "Moving to the Recycle Bin:",
            fileops::Op::File(files::FileOp::Delete) | fileops::Op::Purge => "Deleting",
            fileops::Op::Restore => "Restoring",
            fileops::Op::Empty => "Emptying the Recycle Bin:",
            fileops::Op::Extract => "Extracting",
            fileops::Op::Compress | fileops::Op::AddTo => "Compressing",
            fileops::Op::TakeOut => "Deleting",
            fileops::Op::RenameIn => "Renaming",
        };
        let job = fileops::Job {
            op,
            items,
            dest,
            record,
        };
        ops.submit(job, what.clone());
        self.model.note = Some((format!("{verb} {what}…"), false));
        win.invalidate();
    }

    /// Drags the selection (with entry `k` in it) out of the window, on a thread of its own:
    /// `SHDoDragDrop` runs a modal loop until the drop, which must not run in this handler.
    fn start_drag(&mut self, win: Win, k: usize) {
        if self.model.in_recycle_bin() {
            return;
        }
        if !self.model.is_sel(k) {
            self.model.select_only(k);
        }
        let items = self.model.selection();
        if self.model.desktop {
            // What moves when they are dropped on the desktop again (the Recycle Bin too,
            // which is no file to drag anywhere else).
            let m = &self.model;
            self.dragged = (0..m.view.len()).filter(|&k| m.is_sel(k)).collect();
            if items.is_empty() {
                self.moving = true;
                win.set_capture();
                return;
            }
            self.drop_state.borrow_mut().rearranging = Some(self.model.cwd.clone());
        }
        if items.is_empty() {
            return;
        }
        if self.model.elsewhere() {
            // They have to be files first.
            const MOST: u64 = 512 << 20;
            let want: Vec<String> = items
                .iter()
                .filter_map(|p| Some(archive::split(p)?.1))
                .collect();
            let bytes = match &self.model.archive {
                Some(a) if !want.is_empty() => a.amount(&want).1,
                // Of a folder on a phone it isn't known.
                _ => {
                    let all = self.model.entries.iter();
                    let of = all.filter(|e| items.contains(&e.path));
                    of.map(|e| e.size.unwrap_or(MOST / 4)).sum()
                }
            };
            if bytes > MOST {
                let t = "That is a lot: extract it, or copy it, instead of dragging it";
                self.model.note = Some((t.into(), false));
                win.invalidate();
            } else {
                self.take_out(win, items, After::Drag);
            }
            return;
        }
        self.drag_out(win, items);
    }

    /// Drags files out of the window.
    fn drag_out(&mut self, win: Win, items: Vec<PathBuf>) {
        if items.is_empty() {
            return;
        }
        win.invalidate();
        let owner = win.hwnd();
        let spawned = std::thread::Builder::new()
            .name("files-drag".into())
            .spawn(move || {
                let r = crow_win32::com::init_ole()
                    .and_then(|_ole| crow_win32::dragdrop::drag_files(owner, &items));
                if let Err(e) = r {
                    eprintln!("drag failed: {e}");
                }
                win.post(DRAG_DONE, 0, 0);
            });
        match spawned {
            Ok(_) => self.dragging = true,
            Err(e) => eprintln!("could not start the drag: {e}"),
        }
    }

    fn resize_icons(&mut self, win: Win, size: i32) {
        if self.model.icons_off {
            return;
        }
        self.model
            .change_desk(|desk, items| desk.resize(size, items));
        // Pictures of the new size.
        self.model.thumbs.clear();
        self.model.pending.clear();
        let px = dpi::to_px(size as f32, win.dpi()) as u32;
        self.model.desk.arrow = crow_win32::icon::shortcut_arrow(px)
            .and_then(|i| self.model.renderer.image_from_icon(&i).ok());
        win.invalidate();
    }

    /// The desktop's icons are to be shown, or not; to stay lined up, or not.
    fn flip_icons(&mut self, shown: bool, auto: bool) {
        let m = &mut self.model;
        let mut s = crow_config::Settings::load();
        (s.desktop_icons, s.desktop_auto_arrange) = (shown, auto);
        if let Err(e) = s.save() {
            m.note = Some((format!("Couldn't save the choice: {e}"), true));
        }
        m.set_icons(shown, auto);
    }

    /// Lines the desktop's icons up in an order.
    fn sort_icons(&mut self, by: Sort) {
        self.model.sort = by;
        // Newest first; everything else from the start.
        self.model.descending = by == Sort::Modified;
        self.model.selected = None;
        self.model.marked.clear();
        self.model.refresh_view();
        self.model.change_desk(|desk, items| desk.line_up(items));
    }

    /// Selects the next icon whose name starts with `c`.
    fn jump_to(&mut self, win: Win, c: char) {
        let n = self.model.view.len();
        let after = self.model.selected.map_or(0, |k| k + 1);
        let c = c.to_lowercase().next();
        let found = (0..n).map(|i| (after + i) % n.max(1)).find(|&k| {
            let e = &self.model.entries[self.model.view[k]];
            e.lower().chars().next() == c
        });
        if let Some(k) = found {
            self.model.select_only(k);
            win.invalidate();
        }
    }

    /// The desktop's icons were dragged from where the button went down to `at` (client
    /// pixels): they go to the nearest free places there.
    fn drop_icons(&mut self, win: Win, at: (i32, i32)) {
        let d = win.dpi();
        let by = (
            dpi::to_dips(at.0 - self.drag_from.0, d),
            dpi::to_dips(at.1 - self.drag_from.1, d),
        );
        let moved = std::mem::take(&mut self.dragged);
        self.model
            .change_desk(|desk, items| desk.move_by(&moved, by, items));
        win.invalidate();
    }

    /// "More options": what Windows and apps have, which came too late for the menu.
    fn show_more(&mut self, win: Win) {
        let Some(entries) = self.item_menu.late(&self.model.renderer, MI_OPEN_WITH) else {
            self.model.note = Some(("Reading the menu…".into(), false));
            win.invalidate();
            return;
        };
        self.model.note = None;
        win.invalidate();
        if entries.is_empty() {
            self.model.note = Some(("No more options for this item".into(), false));
            return;
        }
        self.show_menu(win, entries, self.menu_at, menu::Placement::AtCursor);
    }

    /// Removes entries from Recent by deleting their shortcuts (the files stay).
    fn forget(&mut self, win: Win, items: &[PathBuf]) {
        let mut n = 0;
        for p in items {
            if let Some(lnk) = self.model.recent_links.get(p)
                && std::fs::remove_file(lnk).is_ok()
            {
                n += 1;
            }
        }
        self.model.note = Some(match n {
            0 => ("Couldn't remove that from Recent".into(), true),
            1 => ("Removed 1 item from Recent".into(), false),
            n => (format!("Removed {n} items from Recent"), false),
        });
        self.model.reload();
        win.invalidate();
    }

    /// Ctrl+Shift+C: the selection's paths as text, quoted, one per line (Explorer's "Copy as
    /// path").
    fn copy_paths(&mut self, win: Win) {
        let items = self.model.selection();
        let items = if items.is_empty() && !is_virtual(&self.model.cwd) {
            vec![self.model.cwd.clone()]
        } else {
            items
        };
        if items.is_empty() {
            return;
        }
        let text: Vec<String> = items
            .iter()
            .map(|p| format!("\"{}\"", p.display()))
            .collect();
        self.model.note = Some(
            match crow_win32::clipboard::set_text(win, &text.join("\r\n")) {
                Ok(()) if items.len() == 1 => (format!("Copied {}", items[0].display()), false),
                Ok(()) => (format!("Copied {} paths", items.len()), false),
                Err(e) => (format!("Can't copy: {}", e.message()), true),
            },
        );
        win.invalidate();
    }

    /// Alt+Enter: the properties of files, in a window of their own.
    fn show_properties(&mut self, win: Win, items: Vec<PathBuf>) {
        #[cfg(test)]
        if !items.is_empty() {
            self.asked_properties = items;
            return;
        }
        let shown = match items.as_slice() {
            // What is no file: Windows knows about it.
            [] => Err("Properties are not available here".into()),
            // What is in an archive, or on a phone.
            [one, ..]
                if phone::is_phone(one) || archive::split(one).is_some_and(|a| !a.1.is_empty()) =>
            {
                Err("Properties are not available here: extract or copy it first".into())
            }
            [one]
                if is_virtual(one) && !archive::inside(one)
                    || one.to_string_lossy().starts_with("::") =>
            {
                match files::properties(win, &one.to_string_lossy()) {
                    true => Ok(()),
                    false => Err("Properties are not available here".into()),
                }
            }
            _ => props::open(&items),
        };
        if let Err(e) = shown {
            self.model.note = Some((e, true));
        }
        win.invalidate();
    }

    /// Alt and a double click on row `k`: its Properties, as in Explorer since Windows 95.
    /// (Not while files are chosen for another app.)
    fn alt_double_click(&mut self, win: Win, k: usize) {
        if self.model.pick.is_some() {
            return;
        }
        self.model.select_only(k);
        if let Some(p) = self.model.selected_entry().map(|e| e.path.clone()) {
            self.show_properties(win, vec![p]);
        }
    }

    /// Ctrl+N: another Files window on the folder shown.
    fn new_window(&mut self) {
        let dir = self.model.cwd.clone();
        self.open_windows(Some(&dir));
    }

    /// Ctrl+C / Ctrl+X: the selection to the clipboard, as Explorer does.
    fn copy_selection(&mut self, win: Win, cut: bool) {
        if self.model.in_recycle_bin() {
            return; // restore first
        }
        let items = self.model.selection();
        if items.is_empty() {
            return;
        }
        if self.model.elsewhere() {
            self.take_out(win, items, After::Copy);
            return;
        }
        let n = items.len();
        self.model.note = Some(match crow_win32::clipboard::set_files(win, &items, cut) {
            Ok(()) => {
                self.model.cut = if cut {
                    items.into_iter().collect()
                } else {
                    HashSet::new()
                };
                let what = if n == 1 {
                    "1 item".into()
                } else {
                    format!("{n} items")
                };
                (
                    format!(
                        "{} {what}: paste with Ctrl+V",
                        if cut { "Cut" } else { "Copied" }
                    ),
                    false,
                )
            }
            Err(e) => (format!("Can't use the clipboard: {}", e.message()), true),
        });
        win.invalidate();
    }

    /// Ctrl+V: files from the clipboard into the current folder (moved when they were cut).
    fn paste(&mut self, win: Win) {
        if self.model.elsewhere() {
            let files = crow_win32::clipboard::get_files(win);
            let takes = self.model.archive_changes() || phone::takes(&self.model.cwd);
            match files {
                Some((items, _)) if takes => {
                    let dest = self.model.cwd.clone();
                    self.submit(win, fileops::Op::AddTo, items, Some(dest), false);
                }
                Some(_) => {
                    let t = match self.model.on_phone() {
                        true => "Open one of its storages first",
                        false => "Things can only be added to ZIP files",
                    };
                    self.model.note = Some((t.into(), false));
                }
                None => {}
            }
            win.invalidate();
            return;
        }
        if is_virtual(&self.model.cwd) {
            return;
        }
        let Some((items, cut)) = crow_win32::clipboard::get_files(win) else {
            self.paste_other(win);
            return;
        };
        let dest = self.model.cwd.clone();
        // Moving items into the folder they are already in does nothing.
        if cut && items.iter().all(|p| p.parent() == Some(dest.as_path())) {
            return;
        }
        let op = if cut {
            files::FileOp::Move
        } else {
            files::FileOp::Copy
        };
        self.submit(win, op, items, Some(dest), true);
        if cut {
            self.model.cut.clear();
            // A cut is pasted once, as in Explorer.
            let _ = crow_win32::clipboard::set_text(win, "");
        }
    }

    fn start_rename(&mut self, win: Win) {
        if is_virtual(&self.model.cwd) && !self.model.archive_changes() {
            return;
        }
        let Some(e) = self.model.selected_entry().cloned() else {
            return;
        };
        if desk::is_special(&e.path) {
            return;
        }
        let mut others = self.model.selection();
        others.retain(|p| *p != e.path);
        if self.model.archive_shown().is_some() || self.model.deep.is_some() {
            others.clear();
        }
        if others.is_empty() {
            self.model.marked.clear();
        }
        let mut r = self.model.renaming(e.path, e.is_dir);
        r.others = others;
        self.model.rename = Some(r);
        self.model.into_view = !self.model.desktop;
        win.invalidate();
    }

    /// A click on a value of the details strip: it is typed into, or the caret goes there.
    fn click_field(&mut self, win: Win, i: usize, size: (f32, f32), x: f32) {
        if self
            .model
            .fields
            .editing
            .as_ref()
            .is_some_and(|e| e.field == i)
        {
            let at = self.model.field_caret_at(size, x);
            if let Some(e) = self.model.fields.editing.as_mut() {
                e.edit.set_caret(at);
            }
        } else {
            self.model.rename = None;
            self.model.path_edit = None;
            self.model.fields.edit(i);
        }
        win.invalidate();
    }

    /// Ends typing a value of the details strip, keeping it or not.
    fn end_field(&mut self, win: Win, keep: bool) {
        if let Err(t) = self.model.fields.finish(keep) {
            self.model.note = Some((t, true));
        }
        win.invalidate();
    }

    /// A key while a value of the details strip is typed.
    fn field_key(&mut self, win: Win, k: u16) {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        if k == VK_TAB.0 && !ctrl {
            // On to the next one that is shown, the value kept.
            let size = Self::size(win);
            let Some(from) = self.model.fields.editing.as_ref().map(|e| e.field) else {
                return;
            };
            self.end_field(win, true);
            if self.model.fields.editing.is_some() {
                return; // it wasn't taken
            }
            let cells = self.model.strip_cells(size);
            let shown: Vec<usize> = cells.iter().filter_map(|c| c.field).collect();
            let mut at = from;
            while let Some(next) = self.model.fields.next(at, shift) {
                if shown.contains(&next) {
                    self.model.fields.edit(next);
                    break;
                }
                at = next;
            }
            return;
        }
        let Some(e) = self.model.fields.editing.as_mut().map(|f| &mut f.edit) else {
            return;
        };
        match k {
            _ if k == VK_RETURN.0 => return self.end_field(win, true),
            _ if k == VK_ESCAPE.0 => return self.end_field(win, false),
            _ if k == VK_UP.0 || k == VK_HOME.0 => e.home(shift),
            _ if k == VK_DOWN.0 || k == VK_END.0 => e.end(shift),
            _ if k == VK_LEFT.0 && ctrl => e.word_left(shift),
            _ if k == VK_RIGHT.0 && ctrl => e.word_right(shift),
            _ if k == VK_LEFT.0 => e.left(shift),
            _ if k == VK_RIGHT.0 => e.right(shift),
            _ if k == VK_BACK.0 => e.backspace(),
            0x2E => e.delete(),
            0x41 if ctrl => e.select_all(),
            0x43 | 0x58 if ctrl => {
                let _ = crow_win32::clipboard::set_text(win, e.copied());
                if k == 0x58 {
                    e.cut();
                }
            }
            0x56 if ctrl => {
                if let Some(t) = crow_win32::clipboard::get_text(win) {
                    e.insert(t.lines().next().unwrap_or(""));
                }
            }
            _ => return,
        }
        win.invalidate();
    }

    /// A key while renaming in place.
    fn rename_key(&mut self, win: Win, k: u16) {
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        let desktop = self.model.desktop;
        let Some(rename::Rename { edit: e, .. }) = self.model.rename.as_mut() else {
            return;
        };
        match k {
            // The name is on several lines there.
            _ if desktop && k == VK_UP.0 => self.model.rename_step(-1, shift),
            _ if desktop && k == VK_DOWN.0 => self.model.rename_step(1, shift),
            _ if k == VK_UP.0 => e.home(shift),
            _ if k == VK_DOWN.0 => e.end(shift),
            _ if k == VK_TAB.0 && !ctrl => return self.rename_next(win, shift),
            _ if k == VK_RETURN.0 => return self.commit_rename(win),
            _ if k == VK_ESCAPE.0 => {
                self.end_rename(win, false);
                return;
            }
            _ if k == VK_LEFT.0 && ctrl => e.word_left(shift),
            _ if k == VK_RIGHT.0 && ctrl => e.word_right(shift),
            _ if k == VK_LEFT.0 => e.left(shift),
            _ if k == VK_RIGHT.0 => e.right(shift),
            _ if k == VK_HOME.0 => e.home(shift),
            _ if k == VK_END.0 => e.end(shift),
            _ if k == VK_BACK.0 => e.backspace(),
            0x2E => e.delete(),
            0x41 if ctrl => e.select_all(),
            0x43 | 0x58 if ctrl => {
                let _ = crow_win32::clipboard::set_text(win, e.copied());
                if k == 0x58 {
                    e.cut();
                }
            }
            0x56 if ctrl => {
                if let Some(t) = crow_win32::clipboard::get_text(win) {
                    let line = t.lines().next().unwrap_or("").chars();
                    let line = line.filter(|&c| !rename::forbidden(c));
                    e.insert(&line.collect::<String>());
                }
            }
            _ => return,
        }
        win.invalidate();
    }

    /// Ctrl+Z: takes back the last rename, new folder, copy or move.
    fn undo(&mut self, win: Win) {
        let Some(u) = self.model.undo.pop() else {
            self.model.note = Some(("Nothing to undo".into(), false));
            win.invalidate();
            return;
        };
        let text = u.describe();
        use fileops::Undo;
        if matches!(
            u,
            Undo::Rename { .. } | Undo::Recycled(_) | Undo::Moved { .. }
        ) {
            self.model.redo.push((self.model.undo.len(), u.clone()));
        }
        match u {
            fileops::Undo::Rename { from, to } => {
                self.model.note = Some(match fileops::rename(&to, &from) {
                    Ok(()) => (text, false),
                    Err(e) => (
                        format!("Can't undo the rename: {}", copying::words(&e)),
                        true,
                    ),
                });
                self.model.reload();
            }
            fileops::Undo::Renames(done) => self.model.note = Some(self.undo_renames(done)),
            fileops::Undo::Created(p) => {
                self.submit(win, files::FileOp::Recycle, vec![p], None, false);
                self.model.note = Some((text, false));
            }
            fileops::Undo::Copied(items) => {
                self.submit(win, files::FileOp::Recycle, items, None, false);
                self.model.note = Some((text, false));
            }
            fileops::Undo::Recycled(t) if t.items.is_empty() => {
                self.model.note = Some((text, true));
            }
            fileops::Undo::Recycled(originals) => {
                let bin = crow_win32::recycle::list().unwrap_or_default();
                let found = fileops::pick_recycled(&bin, &originals);
                if found.is_empty() {
                    self.model.note = Some((
                        "Those items aren't in the Recycle Bin any more".into(),
                        true,
                    ));
                } else {
                    self.submit(win, fileops::Op::Restore, found, None, false);
                    self.model.note = Some((text, false));
                }
            }
            fileops::Undo::Moved { items, back_to } => {
                self.submit(win, files::FileOp::Move, items, Some(back_to), false);
                self.model.note = Some((text, false));
            }
        }
        win.invalidate();
    }

    /// Results from the file operation worker.
    fn on_ops_done(&mut self, win: Win) {
        let Some(ops) = self.ops.as_mut() else { return };
        let mut added = false;
        for d in ops.take() {
            added |= d.job.op == fileops::Op::AddTo;
            if d.job.op.about_the_bin() {
                acts::bin_changed();
            }
            if let Some(i) = self.held.iter().position(|h| h.has(&d.job.items)) {
                self.held.remove(i).let_go();
            }
            let after = self
                .after
                .iter()
                .position(|a| Some(&a.0) == d.job.dest.as_ref());
            if let Some(i) = after {
                let (_, what) = self.after.remove(i);
                match d.result {
                    Ok(true) => self.taken_out(win, what, d.created),
                    Ok(false) => self.model.note = None,
                    Err(e) => self.model.note = Some((format!("Couldn't extract it: {e}"), true)),
                }
                continue;
            }
            if let Some(u) = fileops::Undo::for_done(&d) {
                self.model.undo.push(u);
            }
            let n = d.job.items.len();
            let what = if n == 1 {
                fileops::file_name(&d.job.items[0])
            } else {
                format!("{n} items")
            };
            use fileops::Op;
            self.model.note = Some(match (&d.result, d.job.op) {
                (Err(e), _) => (format!("Couldn't finish: {e}"), true),
                (Ok(false), _) => ("Cancelled; some items may have been done".into(), false),
                (Ok(true), Op::AddTo) if self.model.on_phone() => {
                    (format!("Copied {what} to it"), false)
                }
                (Ok(true), Op::AddTo) => (format!("Added {what} to the archive"), false),
                (Ok(true), Op::TakeOut) => ("Deleted from the archive".into(), false),
                (Ok(true), Op::RenameIn) => ("Renamed".into(), false),
                (Ok(true), _) if !d.job.record => ("Undone".into(), false),
                (Ok(true), Op::File(files::FileOp::Copy)) => (format!("Copied {what}"), false),
                (Ok(true), Op::File(files::FileOp::Move)) => (format!("Moved {what}"), false),
                (Ok(true), Op::File(files::FileOp::Recycle)) => {
                    (format!("Moved {what} to the Recycle Bin"), false)
                }
                (Ok(true), Op::File(files::FileOp::Delete) | Op::Purge) => {
                    ("Deleted for good".into(), false)
                }
                (Ok(true), Op::Restore) => ("Restored to where it was".into(), false),
                (Ok(true), Op::Empty) => ("The Recycle Bin is empty".into(), false),
                (Ok(true), Op::Extract) => (format!("Extracted {what}"), false),
                (Ok(true), Op::Compress) => (format!("Compressed {what}"), false),
            });
            if let (Some((note, _)), 1..) = (&mut self.model.note, d.skipped) {
                note.push_str(&match d.skipped {
                    1 => "; 1 was left as it was".to_string(),
                    n => format!("; {n} were left as they were"),
                });
            }
            // Select what a copy or move made here.
            let here = |p: &PathBuf| p.parent() == Some(self.model.cwd.as_path());
            if d.created.first().is_some_and(here) {
                self.model.reload();
                self.land(&d.created);
                *self.model.marked = d.created.iter().cloned().collect();
                self.model.select_path(&d.created[0]);
                if self.model.marked.len() == 1 {
                    self.model.marked.clear();
                }
            }
        }
        self.model.reload();
        if added && self.model.on_phone() {
            self.model.refresh();
        }
        win.invalidate();
    }

    /// Opens a picture in CrowShell's Photos (or its default app without it). `quick`: Space
    /// closes it again.
    fn view_picture(&mut self, p: &Path, quick: bool) {
        let photos = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.join("crowshell-photos.exe")))
            .filter(|e| e.is_file());
        let file = p.to_string_lossy();
        let r = match photos {
            Some(exe) => {
                let quick = if quick { "--quick " } else { "" };
                crow_win32::shell::run(&exe.to_string_lossy(), &format!("{quick}\"{file}\""))
            }
            None => crow_win32::shell::open(&file),
        };
        if let Err(e) = r {
            self.model.note = Some((format!("Can't open {file}: {}", e.message()), true));
        }
    }

    /// Ejects a drive, off this thread; a window that shows it goes home first.
    fn eject(&mut self, win: Win, drive: &Path) {
        let Some(letter) = drive_letter(drive) else {
            return;
        };
        if self.model.cwd.starts_with(drive)
            && let Some(home) = files::known_folder(Known::Profile)
        {
            self.navigate(win, |m| m.open_dir(home.into(), false));
        }
        self.model.note = Some((format!("Ejecting {letter}:"), false));
        let _ = std::thread::Builder::new()
            .name("files-eject".into())
            .spawn(move || {
                // What this window had open there is closed by now.
                std::thread::sleep(std::time::Duration::from_millis(300));
                let note = match crow_win32::diskimage::eject(letter) {
                    Ok(()) => (format!("{letter}: can be taken out"), false),
                    Err(e) => (
                        format!("{letter}: is still in use: {}", e.message().trim_end()),
                        true,
                    ),
                };
                if let Ok(mut n) = EJECTED_NOTE.lock() {
                    *n = Some(note);
                }
                win.post(EJECTED, 0, 0);
            });
    }

    fn on_menu_pick(&mut self, win: Win, id: usize) {
        if id >= desk_menu::FIRST {
            self.desk_menu.run(win.hwnd(), id, move |e| {
                if let Some(e) = e {
                    say_later(e);
                    win.post(EJECTED, 0, 0);
                }
            });
            // Read again for the next time: an app may have changed its entries.
            self.desk_menu.start(win, DESK_MENU);
            return;
        }
        if self.item_menu.run(win.hwnd(), id, move |e| {
            if let Some(e) = e {
                say_later(e);
                win.post(EJECTED, 0, 0);
            }
            // Whatever it did to the folder, show it.
            win.post(FOLDER_CHANGED, 0, 0);
        }) {
            return;
        }
        if self.on_view_pick(win, id) || self.on_send_pick(win, id) {
            return;
        }
        if self.on_past_pick(win, id) || self.on_drop_pick(win, id) || self.on_tab_pick(win, id) {
            return;
        }
        if id >= MI_FILTER {
            if let Some(p) = &mut self.model.pick {
                p.choose_kind(id - MI_FILTER);
                self.model.refresh_view();
                self.model.selected = None;
                win.invalidate();
            }
            return;
        }
        self.landing = None;
        let target = self.menu_target.take();
        if self.model.desktop && target.is_none() {
            let (x, y) = win.screen_to_client(self.menu_at.0, self.menu_at.1);
            let dip = |px| dpi::to_dips(px, win.dpi());
            self.landing = Some((dip(x), dip(y)));
        }
        let path = target.clone().unwrap_or_else(|| self.model.cwd.clone());
        if target.is_none() && needs_a_file(id) {
            return;
        }
        if self.model.desktop && [MI_NEW_FOLDER, MI_NEW_TEXT, MI_RENAME].contains(&id) {
            // The name is typed here, not in the window Windows turned to when the menu closed.
            win.hwnd().activate();
        }
        match id {
            // A place in the sidebar.
            MI_OPEN if self.model.selected_entry().is_none_or(|e| e.path != path) => {
                self.navigate(win, |m| m.open_dir(path, true));
            }
            MI_OPEN => self.open_selected(win),
            MI_NEW_WINDOW => {
                let items = self.model.selection();
                let several = items.len() > 1 && items.contains(&path);
                self.open_windows((!several).then_some(path.as_path()));
            }
            MI_ADMIN => acts::run_as(&path),
            MI_SHORTCUT => {
                let items = self.model.selection();
                let items = if items.contains(&path) {
                    items
                } else {
                    vec![path]
                };
                match items
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
                {
                    Some(dir) => self.make_shortcuts(win, &items, &dir),
                    None => return,
                }
            }
            MI_PASTE_SHORTCUT => {
                if let Some((items, _)) = crow_win32::clipboard::get_files(win) {
                    self.make_shortcuts(win, &items, &path);
                }
            }
            MI_COPY_PATH if self.model.marked.len() > 1 && self.model.marked.contains(&path) => {
                self.copy_paths(win);
            }
            MI_COPY_PATH => {
                self.model.note = Some(
                    match crow_win32::clipboard::set_text(win, &path.to_string_lossy()) {
                        Ok(()) => (format!("Copied {}", path.display()), false),
                        Err(e) => (format!("Can't copy: {}", e.message()), true),
                    },
                );
            }
            MI_PROPERTIES => {
                let items = self.model.selection();
                let items = if items.contains(&path) {
                    items
                } else {
                    vec![path]
                };
                self.show_properties(win, items);
            }
            MI_DELETE => {
                let items = self.model.selection();
                let items = if items.contains(&path) {
                    items
                } else {
                    vec![path]
                };
                self.delete(win, items, false);
            }
            MI_RESTORE | MI_PURGE => {
                let items = self.model.selection();
                let items = if items.contains(&path) {
                    items
                } else {
                    vec![path]
                };
                let op = if id == MI_RESTORE {
                    fileops::Op::Restore
                } else {
                    fileops::Op::Purge
                };
                self.submit(win, op, items, None, false);
            }
            MI_RESTORE_ALL => {
                let all: Vec<PathBuf> = self.model.entries.iter().map(|e| e.path.clone()).collect();
                self.submit(win, fileops::Op::Restore, all, None, false);
            }
            MI_EMPTY => self.submit(win, fileops::Op::Empty, Vec::new(), None, false),
            MI_UNGROUP => {
                let mut all = groups::load();
                all.retain(|g| g.place() != path);
                self.keep_groups(&all);
            }
            _ if (MI_JOIN..=MI_JOIN + 20).contains(&id) => {
                let mut all = groups::load();
                let name = all.get(id - MI_JOIN).map(|g| g.name.clone());
                groups::add(&mut all, name.as_deref(), &path);
                self.keep_groups(&all);
            }
            MI_PIN | MI_UNPIN => self.model.set_pinned(&path, id == MI_PIN),
            MI_EJECT => self.eject(win, &path),
            MI_HIDDEN => self.model.toggle_hidden(),
            MI_SELECT_ALL => self.model.select_all(),
            MI_SELECT_NONE => self.model.select_none(),
            MI_INVERT => {
                // The right click let go of it.
                let was = std::mem::take(&mut self.was_selected);
                *self.model.marked = was.into_iter().collect();
                self.model.invert_selection();
            }
            MI_NEW_LINK => self.choose_link(win, path),
            MI_GADGETS => {
                let exe = std::env::current_exe().unwrap_or_default();
                let gadgets = exe.with_file_name("crowshell-gadgets.exe");
                if let Err(e) = crow_win32::shell::run(&gadgets.to_string_lossy(), "--gallery") {
                    self.model.note = Some((format!("Can't open Gadgets: {}", e.message()), true));
                }
            }
            MI_DISPLAY | MI_PERSONALIZE | MI_NETWORK_DRIVES => {
                let page = match id {
                    MI_DISPLAY => "display",
                    MI_NETWORK_DRIVES => "sharing",
                    _ => "personalization",
                };
                let settings = std::env::current_exe()
                    .ok()
                    .and_then(|p| Some(p.parent()?.join("crowshell-settings.exe")))
                    .filter(|p| p.is_file());
                let r = match settings {
                    Some(s) => crow_win32::shell::run(&s.to_string_lossy(), page),
                    None => crow_win32::shell::open(if id == MI_DISPLAY {
                        "ms-settings:display"
                    } else {
                        "ms-settings:personalization"
                    }),
                };
                if let Err(e) = r {
                    self.model.note = Some((format!("Can't open Settings: {}", e.message()), true));
                }
            }
            MI_OPEN_WITH => {
                if let Err(e) = crow_win32::filesapp::open_with(&path) {
                    self.model.note = Some((e.to_string(), true));
                }
            }
            MI_VIEW => self.view_picture(&path, false),
            MI_PRINT => {
                let mut items = self.model.selection();
                items.retain(|p| preview::prints(p));
                if !items.contains(&path) {
                    items = vec![path];
                }
                if let Err(e) = preview::print(&items) {
                    self.model.note = Some((format!("Can't print: {}", e.message()), true));
                }
            }
            MI_NEW_TEXT => {
                self.model.new_text_document();
                self.land_selected();
            }
            MI_MORE => self.show_more(win),
            MI_LOCATION => {
                if let Some(dir) = path.parent().map(Path::to_path_buf) {
                    self.navigate(win, |m| m.reveal(dir, &path));
                }
            }
            MI_FORGET => {
                let items = self.model.selection();
                let items = if items.contains(&path) {
                    items
                } else {
                    vec![path]
                };
                self.forget(win, &items);
            }
            MI_EXTRACT => {
                let file = self.model.archive_shown().map_or(path, Path::to_path_buf);
                let dest = fileops::folder_for(&file);
                self.submit(win, fileops::Op::Extract, vec![file], Some(dest), true);
            }
            MI_EXTRACT_HERE => {
                let dest = path.parent().map(Path::to_path_buf);
                self.submit(win, fileops::Op::Extract, vec![path], dest, true);
            }
            MI_EXTRACT_TO => {
                let file = self.model.archive_shown().map(Path::to_path_buf);
                let items = match (file, &target) {
                    // All of it.
                    (Some(f), None) => vec![f],
                    _ => {
                        let items = self.model.selection();
                        match items.contains(&path) {
                            true => items,
                            false => vec![path],
                        }
                    }
                };
                self.send_somewhere(win, fileops::Op::Extract, items);
            }
            MI_INSIDE if self.model.desktop => self.open_windows(Some(&path)),
            MI_INSIDE => {
                self.model.unreadable = None;
                self.navigate(win, |m| m.open_dir(path, true));
            }
            MI_COMPRESS => {
                let items = self.model.selection();
                let items = if items.contains(&path) {
                    items
                } else {
                    vec![path]
                };
                let dest = Some(self.model.cwd.clone());
                self.submit(win, fileops::Op::Compress, items, dest, true);
            }
            MI_CUT | MI_COPY => self.copy_selection(win, id == MI_CUT),
            MI_PASTE => self.paste(win),
            MI_RENAME => self.start_rename(win),
            MI_UNDO => self.undo(win),
            MI_TERMINAL => {
                let dir = if path.is_dir() {
                    path
                } else {
                    path.parent().map(Path::to_path_buf).unwrap_or(path)
                };
                if let Err(e) = open_terminal(&dir, None) {
                    self.model.note = Some((format!("Could not open the terminal: {e}"), true));
                }
            }
            MI_NEW_TAB => {
                let dir = if path.is_dir() || is_virtual(&path) {
                    path
                } else {
                    path.parent().map(Path::to_path_buf).unwrap_or(path)
                };
                self.model.new_tab(dir, false);
            }
            MI_NEW_FOLDER => {
                self.model.new_folder();
                self.land_selected();
            }
            MI_REFRESH => {
                self.model.refresh();
                if self.model.desktop {
                    self.desk_menu.start(win, DESK_MENU);
                    self.look_at_bin(win);
                    self.draw_afresh();
                }
            }
            desk_menu::LARGE => self.resize_icons(win, 96),
            desk_menu::MEDIUM => self.resize_icons(win, 48),
            desk_menu::SMALL => self.resize_icons(win, 32),
            desk_menu::AUTO => {
                let m = &self.model;
                self.flip_icons(!m.icons_off, !m.desk.auto);
            }
            desk_menu::ICONS => {
                let m = &self.model;
                self.flip_icons(m.icons_off, m.desk.auto);
            }
            desk_menu::BY_NAME => self.sort_icons(Sort::Name),
            desk_menu::BY_SIZE => self.sort_icons(Sort::Size),
            desk_menu::BY_TYPE => self.sort_icons(Sort::Type),
            desk_menu::BY_DATE => self.sort_icons(Sort::Modified),
            _ => {}
        }
        win.invalidate();
    }

    /// Closes a tab, or the window when it is the last one.
    fn close_tab(&mut self, win: Win, i: usize) {
        let active = i == self.model.active;
        if !self.model.close_tab(i) {
            win.close();
            return;
        }
        if active {
            self.navigate(win, |_| {});
        } else {
            win.invalidate();
        }
    }

    /// Desktop mode: covers the main display with its wallpaper and icons, or, without
    /// Explorer, every display with icons only.
    fn place_desktop(&mut self, win: Win) {
        let mut all = match self.measure {
            Some(_) => measure::displays(),
            None => crow_win32::monitor::all(),
        };
        all.sort_by_key(|(_, main)| !main);
        if !self.model.over_wallpaper {
            all.truncate(1);
        }
        let Some(m) = all
            .iter()
            .map(|(m, _)| m.monitor)
            .reduce(|a, b| crow_win32::PxRect {
                left: a.left.min(b.left),
                top: a.top.min(b.top),
                right: a.right.max(b.right),
                bottom: a.bottom.max(b.bottom),
            })
        else {
            return;
        };
        // Being measured: out of sight.
        let off = self
            .measure
            .as_ref()
            .map_or(0, |_| measure::left() - m.left);
        win.set_rect_px(m.left + off, m.top, m.right + off, m.bottom);
        let d = win.dpi();
        self.model.lay_desk(m, &all, d);
        if !self.model.over_wallpaper {
            self.model.wall = desktop::wallpaper_image(&self.model.renderer, m, d);
        }
        self.draw_afresh();
        win.invalidate();
    }

    /// The desktop is drawn whole the next time, whatever it shows already.
    fn draw_afresh(&mut self) {
        if let Some(l) = &mut self.layered {
            l.forget();
        }
    }

    fn window_title(&self) -> String {
        if self.model.desktop {
            return "Desktop".into();
        }
        if let Some(p) = &self.model.pick {
            return p.title.clone();
        }
        if self.model.options.full_path && !is_virtual(&self.model.cwd) {
            return self.model.cwd.to_string_lossy().into_owned();
        }
        format!("{} - Files", folder_label(&self.model.cwd))
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        // A character outside the first plane (an emoji) comes in two halves: it is handled
        // as one.
        let Some(m) = self.half.join(m) else {
            return Some(0);
        };
        if [
            WM_KEYDOWN,
            WM_SYSKEYDOWN,
            WM_LBUTTONDOWN,
            WM_LBUTTONDBLCLK,
            WM_RBUTTONDOWN,
            WM_MOUSEWHEEL,
            WM_ACTIVATE,
        ]
        .contains(&m.id)
        {
            self.again = None;
        }
        let App { caption, model, .. } = self;
        let control = |x, y| model.hit(Self::size(win), x, y).is_some();
        if let Some(t) = caption
            && let Some(r) = t.on_message(win, &m, control)
        {
            return Some(r);
        }
        match m.id {
            id if id == crow_ui::glass::changed() && id != 0 => {
                if self.model.desktop {
                    crow_ui::glass::load();
                    if self.model.desk.choose_special() {
                        self.model.reload();
                    }
                } else {
                    self.model.opaque = !crow_ui::glass::dress(win);
                }
                win.invalidate();
                Some(0)
            }
            WM_CREATE => {
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                if self.model.desktop {
                    crow_ui::glass::load();
                }
                if !self.model.desktop && !crow_ui::glass::dress(win) {
                    self.model.opaque = true;
                }
                if !self.model.over_wallpaper {
                    self.surface = Some(Surface::new(win, Backend::Software));
                }
                win.set_title(&self.window_title());
                self.rewatch(win);
                self.thumbs = Some(match self.model.desktop {
                    true => thumbs::Thumbs::start_aside(win, THUMB_READY),
                    false => thumbs::Thumbs::start(win, THUMB_READY),
                });
                if self.model.desktop {
                    self.place_desktop(win);
                }
                // (Its thread starts with the first file selected: never on this one.)
                self.model.fields.start(win, FIELDS_READY);
                // The rest once there is something to see.
                win.set_timer(TIMER_SETTLE, 1000);
                Some(0)
            }
            WM_TIMER if m.wparam == said::TIMER => {
                win.kill_timer(said::TIMER);
                self.said_enough(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PUT_AWAY => {
                win.kill_timer(TIMER_PUT_AWAY);
                self.model.put_icons_away();
                Some(0)
            }
            SETTLE | WM_TIMER if m.id == SETTLE || m.wparam == TIMER_SETTLE => {
                win.kill_timer(TIMER_SETTLE);
                if std::mem::replace(&mut self.settled, true) {
                    return Some(0);
                }
                if self.model.desktop {
                    self.look_again(win);
                    self.read_drives(win, None);
                } else {
                    self.keep_files(false);
                }
                self.model.facts.start(win, FACTS_READY);
                // The desktop's own menu has Windows' list of these.
                if !self.model.desktop {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.templates_rx = Some(rx);
                    let _ = std::thread::Builder::new()
                        .name("files-new".into())
                        .spawn(move || {
                            let _com = crow_win32::com::init_sta();
                            if tx.send(sendto::templates()).is_ok() {
                                win.post(TEMPLATES, 0, 0);
                            }
                        });
                }
                self.ops = Some(fileops::Ops::start(win, FILEOP_DONE));
                if !self.model.desktop {
                    self.read_drives(win, None);
                }
                if self.model.desktop {
                    self.desk_menu.start(win, DESK_MENU);
                }
                match crow_win32::dragdrop::register(win, DROP_EVENT, self.drop_state.clone()) {
                    Ok(r) => self.drop_reg = Some(r),
                    Err(e) => eprintln!("dropping files here is unavailable: {e}"),
                }
                match create_menu() {
                    Ok(m) => self.menu = Some(m),
                    Err(e) => eprintln!("context menus unavailable: {e}"),
                }
                Some(0)
            }
            DESK_MENU => {
                self.desk_menu.take();
                if std::mem::take(&mut self.desk_menu_wanted) {
                    self.show_desk_menu(win);
                }
                Some(0)
            }
            SEND => {
                let sent: Vec<Sent> = self.sent.1.try_iter().collect();
                for (op, items, dir) in sent {
                    if items.is_empty() {
                        // It was to be pasted.
                        self.model.note = Some(("There is nothing to paste".into(), false));
                        win.invalidate();
                        continue;
                    }
                    self.submit(win, op, items, Some(dir), true);
                }
                Some(0)
            }
            TEMPLATES => {
                if let Some(t) = self.templates_rx.take().and_then(|r| r.try_recv().ok()) {
                    self.templates = t;
                }
                Some(0)
            }
            FIELDS_READY => {
                if let Some(t) = self.model.fields.take() {
                    self.model.note = Some((t, true));
                }
                win.invalidate();
                Some(0)
            }
            FACTS_READY => {
                self.model.hear_facts();
                win.invalidate();
                Some(0)
            }
            MORE_ICONS => {
                win.invalidate();
                Some(0)
            }
            RICH_READY => {
                if let Some(Ok(h)) = &mut self.rich
                    && h.arrived(m.wparam, m.lparam != 0)
                {
                    win.invalidate();
                }
                Some(0)
            }
            THUMB_READY => {
                if let Some(t) = &self.thumbs {
                    for (key, px, name) in t.take() {
                        if let Some(name) = name {
                            self.model.named(&key, name);
                        }
                        if let Some(key) = key.strip_prefix(thumbs::ICON) {
                            self.model.rechecked(key, px);
                        } else if key.starts_with(preview::KEY) {
                            self.model.set_preview_thumb(&key, px);
                        } else {
                            self.model.add_thumb(key, px);
                        }
                    }
                }
                if self.model.desktop && self.model.unkept && self.model.pending.is_empty() {
                    self.model.keep_icons();
                }
                win.invalidate();
                Some(0)
            }
            FILEOP_DONE => {
                self.on_ops_done(win);
                Some(0)
            }
            DROP_EVENT => {
                let here = self.drop_state.borrow_mut().rearranged.take();
                if let Some(at) = here {
                    self.drop_icons(win, at);
                }
                self.watch_drag(win);
                let dropped = std::mem::take(&mut self.drop_state.borrow_mut().dropped);
                for d in dropped {
                    self.dropped(win, d);
                }
                win.invalidate();
                Some(0)
            }
            SEARCH_PROGRESS => {
                if let Some(d) = &mut self.model.deep {
                    let msgs: Vec<deep::Msg> = d.rx.try_iter().collect();
                    for m in msgs {
                        match m {
                            deep::Msg::Found(v) => self.model.entries.extend(v),
                            deep::Msg::Done { folders, capped } => {
                                d.done = true;
                                d.capped = capped;
                                d.folders = folders;
                            }
                        }
                    }
                    let keep = self.model.selected_entry().map(|e| e.path.clone());
                    self.model.refresh_view();
                    self.model.selected = keep.and_then(|p| {
                        self.model
                            .view
                            .iter()
                            .position(|&i| self.model.entries[i].path == p)
                    });
                    win.invalidate();
                }
                Some(0)
            }
            LINK => {
                let all: Vec<_> = self.links.1.try_iter().collect();
                for (target, dir) in all {
                    self.make_link(win, &target, &dir);
                }
                Some(0)
            }
            FRESH => {
                self.hear_fresh();
                if self.model.gone {
                    self.navigate(win, |_| {});
                }
                win.invalidate();
                Some(0)
            }
            PHONE_READY => {
                self.model.hear_phone();
                win.invalidate();
                Some(0)
            }
            GOTO_READY => {
                if let Some((text, from, to)) = self.going.as_ref().and_then(|r| r.try_recv().ok())
                {
                    self.going = None;
                    // Going elsewhere meanwhile ended what was asked, as in Explorer: the
                    // window is not taken back, nor is a program run in another folder.
                    if from == self.model.cwd {
                        self.went(win, &text, to);
                    }
                }
                Some(0)
            }
            TREE_READY => {
                self.tree_heard(win);
                Some(0)
            }
            WM_TIMER if m.wparam == tree::TIMER => {
                self.open_cursor(win);
                Some(0)
            }
            PLACE_READY => {
                self.model.hear_place();
                self.keep_place_watch();
                if self.model.gone {
                    self.navigate(win, |_| {});
                }
                win.invalidate();
                Some(0)
            }
            ARCHIVE_READY => {
                self.archive_ready(win);
                Some(0)
            }
            SHELL_MENU_READY => {
                if self.item_menu.arrived() {
                    self.show_more(win);
                }
                Some(0)
            }
            DRAG_DONE => {
                self.dragging = false;
                self.drop_state.borrow_mut().rearranging = None;
                self.model.reload();
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == drag::TIMER => {
                self.drag_goes_on(win);
                Some(0)
            }
            WM_RBUTTONDOWN => {
                if self.model.desktop {
                    self.said_enough(win);
                }
                self.focus_back(win);
                let (x, y) = m.point();
                let (dx, dy) = Self::point(win, &m);
                let hit = self.model.hit(Self::size(win), dx, dy);
                self.right_press = match hit {
                    Some(Hit::Row(k)) if self.model.rename.is_none() => Some((x, y, k)),
                    _ => None,
                };
                None
            }
            WM_LBUTTONDOWN => {
                if self.model.desktop {
                    self.said_enough(win);
                }
                self.focus_back(win);
                let (x, y) = m.point();
                let (dx, dy) = Self::point(win, &m);
                if let Some(frame) = self.model.rename_frame() {
                    if frame.contains(dx, dy) {
                        self.model.rename_caret((dx, dy), msg::key_down(VK_SHIFT));
                        self.selecting_text = true;
                        win.set_capture();
                        win.invalidate();
                        return Some(0);
                    }
                    // Elsewhere on the desktop: the name typed is taken, and the click does
                    // what it always does.
                    if self.model.desktop && !self.end_rename(win, true) {
                        return Some(0);
                    }
                }
                let hit = self.model.hit(Self::size(win), dx, dy);
                if !matches!(hit, Some(Hit::Side(_))) && self.model.tree.keys {
                    self.model.tree.keys = false;
                    win.invalidate();
                }
                let plain = !msg::key_down(VK_CONTROL) && !msg::key_down(VK_SHIFT);
                let turned = self.activated.elapsed() > Duration::from_millis(500);
                if let Some(Hit::Row(k)) = hit
                    && plain
                    && turned
                    && self.on_name_again(win, k, (dx, dy))
                {
                    self.again = self.model.path_at(k).cloned();
                }
                if let Some(Hit::Tab(_)) = hit {
                    win.set_capture();
                }
                // It is seen at once which one was clicked.
                if let Some(Hit::Row(k)) = hit
                    && plain
                    && self.model.rename.is_none()
                    && !self.model.is_sel(k)
                    && !self.model.beside_name(k, Self::size(win), dx)
                {
                    self.model.select_only(k);
                    win.invalidate();
                }
                if let (Some(Hit::Pick(pick::Id::Name)), Some(p)) = (hit, &mut self.model.pick) {
                    p.typing = true;
                    p.press(win, &self.model.renderer, (dx, dy), false);
                    win.invalidate();
                }
                self.press = match hit {
                    Some(Hit::Row(k)) if self.model.rename.is_none() => Some((x, y, k)),
                    _ => None,
                };
                self.down = hit;
                if hit == Some(Hit::Scroll) {
                    self.press_bar(win, dy);
                    return None;
                }
                if let Some(Hit::Edge(i)) = hit {
                    self.press_edge(win, i, dx);
                    return None;
                }
                if let Some(Hit::Column(c)) = hit {
                    self.press_column(win, c, dx);
                }
                // Beside the files: a box to select them with.
                let quiet = self.model.rename.is_none() && self.model.path_edit.is_none();
                if quiet && hit.is_none() && self.model.lists(Self::size(win), dx, dy) {
                    let keep = msg::key_down(VK_CONTROL);
                    self.model.begin_band(Self::size(win), (dx, dy), keep);
                    win.set_capture();
                    win.invalidate();
                }
                // On the desktop itself: a box to select icons with.
                if self.model.desktop && self.press.is_none() && self.model.rename.is_none() {
                    let kept = if msg::key_down(VK_CONTROL) {
                        self.model.selection().into_iter().collect()
                    } else {
                        HashSet::new()
                    };
                    self.model.desk.band = Some(desk::Band {
                        from: (dx, dy),
                        to: (dx, dy),
                        kept,
                    });
                    self.model.select_in_band();
                    win.set_capture();
                    win.invalidate();
                }
                None
            }
            ANALYZE_PROGRESS => {
                if let Some(a) = &mut self.model.analysis {
                    a.poll();
                    win.invalidate();
                }
                Some(0)
            }
            FOLDER_CHANGED => {
                if self.changes.wait(std::time::Instant::now()) {
                    win.kill_timer(TIMER_RELOAD);
                    win.set_timer(TIMER_RELOAD, RELOAD_DELAY_MS);
                }
                Some(0)
            }
            measure::PAINT if self.model.desktop => {
                self.paint(win);
                Some(0)
            }
            measure::STEP | WM_TIMER
                if self.measure.is_some()
                    && (m.id == measure::STEP || m.wparam == measure::TIMER) =>
            {
                let timer = m.id == WM_TIMER;
                if timer {
                    self.paint(win);
                }
                let n = self.model.view.len();
                let next = self.measure.as_mut().and_then(|t| t.step(win, n, timer));
                if let Some(k) = next {
                    self.hover_over(win, Some(Hit::Row(k)));
                    self.paint(win);
                }
                Some(0)
            }
            WM_DEVICECHANGE if DEVICES.contains(&m.wparam) => {
                win.kill_timer(TIMER_DEVICES);
                win.set_timer(TIMER_DEVICES, DEVICES_DELAY_MS);
                Some(1)
            }
            WM_TIMER if m.wparam == TIMER_DEVICES => {
                win.kill_timer(TIMER_DEVICES);
                self.devices_changed(win);
                Some(0)
            }
            DRIVES_READY => {
                let read = self.drives_rx.as_ref().and_then(|r| r.try_recv().ok());
                let Some((drives, offline, phones, connected)) = read else {
                    return Some(0);
                };
                self.drives_rx = None;
                self.model.set_offline(offline);
                self.model.set_phones(phones);
                // The phone that is shown was taken out, or another one came.
                if self.model.cwd.as_os_str() == phone::ROOT {
                    self.model.refresh();
                }
                let gone = self.model.set_drives(drives);
                if self.model.in_this_pc() {
                    self.model.reload();
                }
                if gone && let Some(home) = files::known_folder(Known::Profile) {
                    self.model.disk_mode = false;
                    self.navigate(win, |m| m.open_dir(home.into(), false));
                    self.model.note = Some(("The drive was removed".into(), false));
                }
                match connected {
                    Some((p, Ok(()))) => self.navigate(win, |m| m.open_dir(p, true)),
                    Some((p, Err(e))) => {
                        let t = format!("{} can't be connected: {}", p.display(), e.trim_end());
                        self.model.note = Some((t, true));
                    }
                    None => {}
                }
                win.invalidate();
                Some(0)
            }
            EJECTED => {
                if let Ok(mut n) = EJECTED_NOTE.lock()
                    && n.is_some()
                {
                    self.model.note = n.take();
                }
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_RELOAD => {
                win.kill_timer(TIMER_RELOAD);
                let began = std::time::Instant::now();
                self.model.reload();
                self.changes.looked(began.elapsed());
                if self.model.gone {
                    self.navigate(win, |_| {});
                }
                win.invalidate();
                Some(0)
            }
            menu::PICKED => {
                self.on_menu_pick(win, m.wparam);
                Some(0)
            }
            // What was dragged with it was dropped.
            WM_RBUTTONUP if self.dragging => Some(0),
            WM_RBUTTONUP => {
                self.right_press = None;
                let (x, y) = Self::point(win, &m);
                let size = Self::size(win);
                if let Some(frame) = self.model.rename_frame() {
                    if frame.contains(x, y) {
                        return Some(0);
                    }
                    if !self.end_rename(win, true) {
                        return Some(0);
                    }
                }
                match self.model.hit(size, x, y) {
                    Some(Hit::Nav(nav @ (Nav::Back | Nav::Forward))) => self.show_past(win, nav),
                    Some(Hit::Tab(i) | Hit::TabClose(i)) => self.tab_menu(win, m.point(), i),
                    Some(Hit::PathField | Hit::Crumb(_)) => {
                        // Right-click on the path: edit it with everything selected, ready
                        // to copy.
                        self.start_path_edit();
                        win.invalidate();
                    }
                    Some(Hit::Side(i))
                        if matches!(self.model.sidebar.get(i), Some(SideLine::Place(p))
                            if groups::name_of(&p.path).is_some()) =>
                    {
                        if let Some(SideLine::Place(p)) = self.model.sidebar.get(i) {
                            self.menu_target = Some(p.path.clone());
                        }
                        let (x, y) = m.point();
                        let at = win.client_to_screen(x, y);
                        let remove = menu::Entry::Item {
                            id: MI_UNGROUP,
                            glyph: '\u{E711}',
                            label: "Remove the group (its folders stay)".into(),
                            danger: false,
                        };
                        self.show_menu(win, vec![remove], at, menu::Placement::AtCursor);
                    }
                    Some(Hit::Side(i)) => {
                        if let Some(SideLine::Place(p)) = self.model.sidebar.get(i) {
                            let path = p.path.clone();
                            self.open_side_menu(win, m.point(), path);
                        }
                    }
                    Some(Hit::Column(_) | Hit::Edge(_)) => {
                        let (x, y) = m.point();
                        let at = win.client_to_screen(x, y);
                        let entries = self.column_menu();
                        self.show_menu(win, entries, at, menu::Placement::AtCursor);
                    }
                    Some(Hit::Row(k)) => {
                        // A right-click inside the selection keeps it (the menu acts on all
                        // of it); elsewhere it selects that entry alone.
                        if !self.model.is_sel(k) {
                            self.model.select_only(k);
                        } else {
                            self.model.selected = Some(k);
                        }
                        let p = self.model.path_at(k).cloned();
                        win.invalidate();
                        self.open_menu(win, m.point(), p);
                    }
                    _ if self.model.table(size).contains(x, y) => {
                        self.was_selected = self.model.selection();
                        self.model.select_none();
                        win.invalidate();
                        self.open_menu(win, m.point(), None);
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_GETMINMAXINFO if !self.model.desktop => {
                let d = win.dpi();
                let (w, h) = (dpi::to_px(MIN_SIZE.0, d), dpi::to_px(MIN_SIZE.1, d));
                // On a small display, what there is of it.
                let work = crow_win32::monitor::of_window(win.hwnd()).map(|m| m.work);
                let (mw, mh) = work.map_or((w, h), |a| (a.width() / 2, a.height()));
                m.set_min_size(w.min(mw), h.min(mh));
                None
            }
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_SIZE if m.wparam == SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
                Some(0)
            }
            WM_SIZE => {
                win.invalidate();
                Some(0)
            }
            WM_DPICHANGED if !self.model.desktop => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
                Some(0)
            }
            WM_ACTIVATE => {
                // Coming back to the window: show changes made meanwhile (another window may
                // have changed the hidden-items choice too).
                if (m.wparam & 0xFFFF) as u32 != WA_INACTIVE {
                    self.activated = std::time::Instant::now();
                    let hidden = crow_config::Settings::load().files_show_hidden;
                    self.come_to_front(win, hidden);
                    win.invalidate();
                } else if self.model.desktop {
                    // A click on another window takes the name typed.
                    self.end_rename(win, true);
                }
                None
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                if self.selecting_text {
                    let to = Self::point(win, &m);
                    if m.wparam & 0x1 == 0 {
                        self.selecting_text = false;
                        win.release_capture();
                    } else if self.model.rename_caret(to, true) {
                        win.invalidate();
                    }
                    return Some(0);
                }
                if self.model.desk.band.is_some() {
                    let to = Self::point(win, &m);
                    if let Some(b) = &mut self.model.desk.band {
                        b.to = to;
                    }
                    self.model.select_in_band();
                    win.invalidate();
                    return Some(0);
                }
                if self.edge.is_some() && m.wparam & 0x1 == 0 {
                    self.release_edge(win);
                }
                if m.wparam & 0x1 != 0 && self.drag_tab(win, Self::point(win, &m)) {
                    return Some(0);
                }
                if self.move_edge(win, Self::point(win, &m).0) {
                    return Some(0);
                }
                if self.column.is_some() && m.wparam & 0x1 == 0 {
                    self.release_column(win);
                }
                if self.move_column(win, Self::point(win, &m).0) {
                    return Some(0);
                }
                if self.model.bar_held.is_some() {
                    if m.wparam & 0x1 == 0 {
                        self.release_bar(win);
                    }
                    self.drag_bar(win, Self::point(win, &m).1);
                    return Some(0);
                }
                if self.model.band.is_some() {
                    match m.wparam & 0x1 {
                        0 => self.end_band(win),
                        _ => self.drag_band(win, Self::point(win, &m)),
                    }
                    return Some(0);
                }
                if m.wparam & 0x2 == 0 {
                    self.right_press = None;
                } else if let Some((px, py, k)) = self.right_press.filter(|_| !self.dragging) {
                    let (x, y) = m.point();
                    let far = dpi::to_px(DRAG_START_DIPS, win.dpi());
                    let file = self.model.path_at(k).is_some_and(|p| !desk::is_special(p));
                    if file && ((x - px).abs() > far || (y - py).abs() > far) {
                        self.right_press = None;
                        self.drag_from = (px, py);
                        self.start_drag(win, k);
                    }
                    return Some(0);
                }
                // Left button held on an entry and moved far enough: drag the selection out.
                if m.wparam & 0x1 != 0
                    && !self.dragging
                    && let Some((px, py, k)) = self.press
                {
                    let (x, y) = m.point();
                    let far = dpi::to_px(DRAG_START_DIPS, win.dpi());
                    if (x - px).abs() > far || (y - py).abs() > far {
                        self.press = None;
                        self.down = None;
                        self.again = None;
                        let d = win.dpi();
                        let from = (dpi::to_dips(px, d), dpi::to_dips(py, d));
                        let size = Self::size(win);
                        if self.model.beside_name(k, size, from.0) {
                            let keep = msg::key_down(VK_CONTROL);
                            self.model.begin_band(size, from, keep);
                            win.set_capture();
                            self.drag_band(win, Self::point(win, &m));
                            return Some(0);
                        }
                        self.drag_from = (px, py);
                        self.start_drag(win, k);
                        return Some(0);
                    }
                } else if m.wparam & 0x1 == 0 {
                    self.press = None;
                }
                let (x, y) = Self::point(win, &m);
                let hit = self.model.hit(Self::size(win), x, y);
                self.hover_over(win, hit);
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.hover_over(win, None);
                Some(0)
            }
            WM_MOUSEWHEEL if self.model.desktop => {
                if msg::key_down(VK_CONTROL) {
                    let now = self.model.desk.icon as i32;
                    let i = desk::SIZES.iter().position(|s| *s == now).unwrap_or(1);
                    let i = if m.wheel_delta() > 0 {
                        (i + 1).min(desk::SIZES.len() - 1)
                    } else {
                        i.saturating_sub(1)
                    };
                    self.resize_icons(win, desk::SIZES[i]);
                }
                Some(0)
            }
            // Typing goes to the icon whose name starts with it.
            WM_CHAR if self.model.desktop && self.model.rename.is_none() => {
                if let Some(c) = char::from_u32(m.wparam as u32).filter(|c| *c > ' ') {
                    self.jump_to(win, c);
                }
                Some(0)
            }
            WM_MOUSEWHEEL if msg::key_down(VK_CONTROL) => {
                let all = ViewMode::ALL;
                let now = all.iter().position(|v| *v == self.model.mode).unwrap_or(0);
                let next = if m.wheel_delta() > 0 {
                    now.saturating_sub(1)
                } else {
                    (now + 1).min(all.len() - 1)
                };
                self.model.set_view(all[next]);
                win.invalidate();
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let size = Self::size(win);
                let notches = m.wheel_delta() as f32 / 120.0;
                // Over the sidebar: scroll it (the wheel's point is in screen pixels).
                let (sx, sy) = m.point();
                let (cx, _) = win.screen_to_client(sx, sy);
                if dpi::to_dips(cx, win.dpi()) < SIDEBAR_W {
                    let max = self.model.side_max_scroll(size);
                    let page = self.model.side_area(size).h;
                    let next = (self.model.side_scroll
                        - crow_win32::wheel::by(notches, 48.0, page))
                    .clamp(0.0, max);
                    if next != self.model.side_scroll {
                        self.model.side_scroll = next;
                        win.invalidate();
                    }
                    return Some(0);
                }
                let area = self.model.analysis_area(size);
                if let Some(a) = &mut self.model.analysis {
                    a.wheel(notches, area);
                    win.invalidate();
                    return Some(0);
                }
                let page = self.model.table(size).h;
                let next = (self.model.scroll - crow_win32::wheel::by(notches, 96.0, page))
                    .clamp(0.0, self.model.max_scroll(size));
                if next != self.model.scroll {
                    self.model.scroll = next;
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP if self.selecting_text => {
                self.selecting_text = false;
                win.release_capture();
                Some(0)
            }
            WM_LBUTTONUP if self.model.desk.band.is_some() => {
                self.model.desk.band = None;
                win.release_capture();
                win.invalidate();
                Some(0)
            }
            WM_LBUTTONUP if self.release_bar(win) || self.release_edge(win) => Some(0),
            WM_LBUTTONUP if self.release_column(win) => Some(0),
            WM_LBUTTONUP if self.drop_tab(win, Self::point(win, &m)) => Some(0),
            WM_SETCURSOR if matches!(self.model.hover, Some(Hit::Edge(_))) => {
                crow_win32::cursor::set(crow_win32::cursor::Cursor::Horizontal);
                Some(1)
            }
            WM_LBUTTONUP if self.model.band.is_some() => {
                self.end_band(win);
                Some(0)
            }
            WM_TIMER if m.wparam == select::TIMER => {
                self.scroll_band(win);
                Some(0)
            }
            WM_LBUTTONUP if self.moving => {
                self.moving = false;
                win.release_capture();
                let at = m.point();
                self.drop_icons(win, at);
                Some(0)
            }
            WM_LBUTTONUP => {
                self.press = None;
                let (x, y) = Self::point(win, &m);
                let size = Self::size(win);
                let down = self.down.take();
                // What has come under the mouse since (the folder that a double click opened)
                // isn't clicked.
                let hit = match self.model.hit(size, x, y) {
                    Some(Hit::Row(_) | Hit::Tick(_)) if down.is_none() => return Some(0),
                    hit => hit,
                };
                if let Some(Hit::Typed(i)) = hit {
                    if let Some(t) = self.model.typed.list.get(i).cloned() {
                        self.go_to_typed(win, &t);
                    }
                    return Some(0);
                }
                if hit != Some(Hit::PathField) && self.model.path_edit.take().is_some() {
                    win.invalidate();
                }
                let search = hit == Some(Hit::Search);
                if std::mem::replace(&mut self.model.searching, search) != search {
                    win.invalidate();
                }
                // A click elsewhere keeps the value typed in the details strip, as Enter does.
                if let Some(e) = &self.model.fields.editing
                    && hit != Some(Hit::Field(e.field))
                {
                    self.end_field(win, true);
                }
                // A click anywhere ends an in-place rename with the name typed, as in Explorer
                // (on the desktop, pressing the button did).
                if self.model.rename.is_some() && !self.model.desktop && !self.end_rename(win, true)
                {
                    return Some(0);
                }
                if let (Some(p), Some(Hit::Row(_) | Hit::PathField)) = (&mut self.model.pick, hit) {
                    p.typing =
                        p.what == crow_win32::filesapp::Pick::Save && hit != Some(Hit::PathField);
                }
                match hit {
                    Some(Hit::Field(i)) => self.click_field(win, i, size, x),
                    Some(Hit::Star(i, n)) => {
                        self.model.fields.rate(i, n);
                        win.invalidate();
                    }
                    Some(Hit::Pick(id)) => self.click_pick(win, id),
                    Some(Hit::Search) => self.model.begin_search(),
                    Some(Hit::Scroll | Hit::Edge(_) | Hit::Typed(_)) => {} // (Typed: above)
                    Some(Hit::PathField) => {
                        if self.model.path_edit.is_some() {
                            let at = self.model.path_caret_at(size, x);
                            if let Some(e) = self.model.path_edit.as_mut() {
                                e.set_caret(at);
                            }
                        } else {
                            self.start_path_edit();
                        }
                        win.invalidate();
                    }
                    Some(Hit::Side(i))
                        if matches!(self.model.sidebar.get(i), Some(SideLine::Header(_))) =>
                    {
                        self.navigate(win, |m| m.open_dir(pc::THIS_PC.into(), true));
                    }
                    Some(Hit::Side(i)) if self.model.options.tree => {
                        // The keys go to the tree now.
                        let node = self.model.twig_at(i).map(|t| t.node.clone());
                        self.model.tree.keys = true;
                        self.model.tree.cursor = node;
                        win.kill_timer(tree::TIMER);
                        if self.model.chevron_at(i, x) {
                            self.model.toggle_twig(i);
                            self.tree_changed(win);
                        } else {
                            self.open_side(win, i);
                        }
                    }
                    Some(Hit::Side(i)) => self.open_side(win, i),
                    Some(Hit::Nav(Nav::Back)) => self.navigate(win, Model::go_back),
                    Some(Hit::Nav(Nav::Forward)) => self.navigate(win, Model::go_forward),
                    Some(Hit::Nav(Nav::Up)) => self.navigate(win, Model::go_up),
                    Some(Hit::Nav(Nav::Refresh)) => self.navigate(win, Model::refresh),
                    Some(Hit::Nav(Nav::NewFolder)) => self.navigate(win, Model::new_folder),
                    Some(Hit::DiskUsage) => {
                        self.model.disk_mode = !self.model.disk_mode;
                        if self.model.disk_mode {
                            self.start_analysis(win);
                        } else {
                            self.model.analysis = None;
                        }
                        self.model.set_hover(None);
                        win.invalidate();
                    }
                    Some(Hit::Analyze(h)) => {
                        if let Some(a) = &mut self.model.analysis {
                            a.click(h);
                        }
                        win.invalidate();
                    }
                    Some(Hit::Tab(i)) => self.navigate(win, |m| m.switch_tab(i)),
                    Some(Hit::TabClose(i)) => self.close_tab(win, i),
                    Some(Hit::NewTab) => {
                        let dir = self.model.cwd.clone();
                        self.navigate(win, |m| m.new_tab(dir, true));
                    }
                    Some(Hit::Nav(Nav::Preview)) => self.toggle_preview(win),
                    Some(Hit::Nav(Nav::ViewMode)) => {
                        let at = self.model.nav_buttons(size).into_iter();
                        let r = at.filter(|b| b.0 == Nav::ViewMode).map(|b| b.1).next();
                        let r = r.unwrap_or_default();
                        let d = win.dpi();
                        let at = (dpi::to_px(r.x, d), dpi::to_px(r.bottom() + 4.0, d));
                        let at = win.client_to_screen(at.0, at.1);
                        let entries = self.view_menu();
                        self.show_menu(win, entries, at, menu::Placement::AtCursor);
                    }
                    Some(Hit::Switch(i)) => {
                        self.model.flip(i);
                        self.tree_follows(win);
                        win.invalidate();
                    }
                    Some(Hit::Tick(k)) => {
                        self.model.toggle(k);
                        win.invalidate();
                    }
                    Some(Hit::CrumbMore(i)) => {
                        let crumbs = self.model.crumbs(size);
                        if let Some((_, p, _)) = crumbs.get(i).filter(|c| pc::is_server(&c.1)) {
                            // It isn't asked what else it has while the window waits.
                            let p = p.clone();
                            self.navigate(win, |m| m.open_above(p));
                        } else if let (Some((_, p, r)), Some((_, next, _))) =
                            (crumbs.get(i), crumbs.get(i + 1))
                        {
                            let d = win.dpi();
                            let at = (dpi::to_px(r.right(), d), dpi::to_px(r.bottom() + 6.0, d));
                            let at = win.client_to_screen(at.0, at.1);
                            let entries = self.beside_menu(p, next);
                            self.show_menu(win, entries, at, menu::Placement::AtCursor);
                        }
                    }
                    Some(Hit::Crumb(i)) => {
                        if let Some((_, p, _)) = self.model.crumbs(size).get(i) {
                            let p = p.clone();
                            self.navigate(win, |m| m.open_above(p));
                        }
                    }
                    Some(Hit::Column(s)) => {
                        self.model.sort_by(s);
                        win.invalidate();
                    }
                    // Another than the one the button went down on.
                    Some(Hit::Row(_)) if down != hit => {}
                    Some(Hit::Row(k)) => {
                        if msg::key_down(VK_SHIFT) {
                            self.model.extend_to(k);
                        } else if msg::key_down(VK_CONTROL) {
                            self.model.toggle(k);
                        } else {
                            self.model.select_only(k);
                            if self.again.is_some() {
                                let ms = crow_win32::inputprefs::double_click_ms();
                                win.set_timer(naming::TIMER, ms);
                            }
                            if self.model.options.single_click && !self.model.desktop {
                                let mut note = None;
                                self.navigate(win, |m| note = m.activate());
                                self.pick_done(win);
                                if let Some(n) = note {
                                    self.model.note = Some((n, true));
                                }
                            }
                        }
                        win.invalidate();
                    }
                    None => {
                        if self.model.table(size).contains(x, y) {
                            self.model.selected = None;
                            self.model.marked.clear();
                            win.invalidate();
                        }
                    }
                }
                Some(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = Self::point(win, &m);
                let hit = self.model.hit(Self::size(win), x, y);
                self.down = hit.filter(|h| !matches!(h, Hit::Row(_)));
                if hit == Some(Hit::Scroll) {
                    self.press_bar(win, y);
                    return Some(0);
                }
                if let Some(Hit::Edge(i)) = hit {
                    self.fit_edge(win, i);
                    return Some(0);
                }
                if let Some(frame) = self.model.rename_frame() {
                    if frame.contains(x, y) {
                        self.model.rename_caret((x, y), false);
                        if let Some(r) = &mut self.model.rename {
                            r.edit.select_word(r.edit.caret);
                        }
                        win.invalidate();
                        return Some(0);
                    }
                    if !self.end_rename(win, true) {
                        return Some(0);
                    }
                }
                // A folder of the tree opens or closes, as in Windows.
                if let Some(Hit::Side(i)) = hit
                    && self.model.options.tree
                    && !self.model.chevron_at(i, x)
                    && self.model.toggle_twig(i)
                {
                    self.tree_changed(win);
                    return Some(0);
                }
                if let Some(Hit::Analyze(h)) = self.model.hit(Self::size(win), x, y) {
                    let target = self.model.analysis.as_mut().and_then(|a| {
                        let p = a.path_at(h);
                        a.double_click(h);
                        p
                    });
                    // A file: show it in its folder.
                    if let Some((path, false)) = target
                        && let Some(dir) = path.parent().map(Path::to_path_buf)
                    {
                        self.navigate(win, |m| m.reveal(dir, &path));
                    }
                    win.invalidate();
                    return Some(0);
                }
                if let Some(Hit::Row(k)) = self.model.hit(Self::size(win), x, y)
                    && msg::key_down(VK_MENU)
                {
                    self.alt_double_click(win, k);
                } else if let Some(Hit::Row(k)) = self.model.hit(Self::size(win), x, y)
                    && (self.model.desktop || !self.model.options.single_click)
                {
                    self.model.select_only(k);
                    let mut note = None;
                    self.navigate(win, |m| note = m.activate());
                    self.pick_done(win);
                    if let Some(n) = note {
                        eprintln!("{n}");
                        self.model.note = Some((n, true));
                    }
                }
                Some(0)
            }
            WM_TIMER if m.wparam == naming::TIMER => {
                win.kill_timer(naming::TIMER);
                let p = self.again.take();
                let now = self.model.selected_entry().map(|e| &e.path);
                if p.is_some() && p.as_ref() == now && self.model.marked.len() <= 1 {
                    self.start_rename(win);
                }
                Some(0)
            }
            BIN => {
                self.look_at_bin(win);
                Some(0)
            }
            // The menu key, and what does the same.
            WM_KEYDOWN
                if m.vkey() == 0x5D
                    && self.model.rename.is_none()
                    && self.model.fields.editing.is_none()
                    && self.model.path_edit.is_none() =>
            {
                self.menu_by_key(win);
                Some(0)
            }
            WM_SYSKEYDOWN if m.vkey() == 0x79 && msg::key_down(VK_SHIFT) => {
                self.menu_by_key(win);
                Some(0)
            }
            WM_XBUTTONUP => {
                // The name being typed is taken first, as a click would.
                if !self.model.desktop && !self.end_rename(win, true) {
                    return Some(1);
                }
                // XBUTTON1 = back, XBUTTON2 = forward (high word of wparam).
                match (m.wparam >> 16) & 0xFFFF {
                    1 => self.navigate(win, Model::go_back),
                    2 => self.navigate(win, Model::go_forward),
                    _ => {}
                }
                Some(1)
            }
            WM_SYSKEYDOWN => {
                let k = m.vkey();
                // The desktop has no history or path bar.
                if self.model.desktop && [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, b'D' as u16].contains(&k)
                {
                    return Some(0);
                }
                // Elsewhere, or about the selection: the name being typed is taken first.
                let leaves = [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, b'D' as u16, VK_RETURN.0];
                if leaves.contains(&k) && !self.model.desktop && !self.end_rename(win, true) {
                    return Some(0);
                }
                if k == VK_RETURN.0 {
                    // Alt+Enter: Properties of the selection (or of the folder shown).
                    let mut items = self.model.selection();
                    if items.is_empty() && self.model.selected.is_none() {
                        items.push(self.model.cwd.clone());
                    } else if items.is_empty()
                        && self.model.in_this_pc()
                        && let Some(e) = self.model.selected_entry()
                    {
                        items.push(e.path.clone());
                    }
                    self.show_properties(win, items);
                } else if k == b'D' as u16 {
                    self.start_path_edit();
                    win.invalidate();
                } else if k == b'P' as u16 && !self.model.desktop {
                    self.toggle_preview(win);
                } else if k == VK_LEFT.0 {
                    self.navigate(win, Model::go_back);
                } else if k == VK_RIGHT.0 {
                    self.navigate(win, Model::go_forward);
                } else if k == VK_UP.0 {
                    self.navigate(win, Model::go_up);
                } else {
                    return None;
                }
                Some(0)
            }
            // The desktop has no path bar, tabs or filter, and isn't closed by keys (the dock
            // closes it with a posted WM_CLOSE).
            WM_SYSCOMMAND if self.model.desktop && (m.wparam & 0xFFF0) == 0xF060 => {
                // Alt+F4: the PC is meant.
                if let Ok(exe) = std::env::current_exe()
                    && let Err(e) = std::process::Command::new(exe).arg("--shut-down").spawn()
                {
                    eprintln!("what to do isn't asked: {e}");
                }
                Some(0)
            }
            // Another scale may come without the other message.
            WM_DISPLAYCHANGE | WM_DPICHANGED if self.model.desktop => {
                if let Some(Err(e)) = self.walls.as_mut().map(desktop::Walls::fit) {
                    eprintln!("no wallpaper on a new display: {e}");
                }
                self.place_desktop(win);
                Some(0)
            }
            // SPI_SETDESKWALLPAPER (20): the wallpaper changed.
            WM_SETTINGCHANGE if self.model.desktop && m.wparam == 20 => {
                self.place_desktop(win);
                Some(0)
            }
            WM_KEYDOWN
                if self.model.desktop
                    && self.model.rename.is_none()
                    && (m.vkey() == VK_BACK.0
                        || m.vkey() == 0x73
                        || (msg::key_down(VK_CONTROL)
                            && [b'W' as u16, b'T' as u16, b'L' as u16, VK_TAB.0]
                                .contains(&m.vkey()))) =>
            {
                Some(0)
            }
            WM_KEYDOWN if self.model.fields.editing.is_some() => {
                self.field_key(win, m.vkey());
                Some(0)
            }
            WM_CHAR if self.model.fields.editing.is_some() => {
                if let Some(c) =
                    char::from_u32(m.wparam as u32).filter(|&c| c >= ' ' && c != '\u{7f}')
                    && let Some(e) = self.model.fields.editing.as_mut()
                {
                    e.edit.insert(c.encode_utf8(&mut [0; 4]));
                    win.invalidate();
                }
                Some(0)
            }
            WM_KEYDOWN if self.model.rename.is_some() => {
                self.rename_key(win, m.vkey());
                Some(0)
            }
            WM_CHAR if self.model.rename.is_some() => {
                if let Some(c) =
                    char::from_u32(m.wparam as u32).filter(|&c| c >= ' ' && c != '\u{7f}')
                    && !rename::forbidden(c)
                    && let Some(r) = self.model.rename.as_mut()
                {
                    r.edit.insert(c.encode_utf8(&mut [0; 4]));
                    win.invalidate();
                }
                Some(0)
            }
            WM_KEYDOWN if self.model.path_edit.is_some() => {
                self.path_key(win, m.vkey());
                Some(0)
            }
            WM_CHAR if self.model.path_edit.is_some() => {
                self.model.typed.at = None;
                if let Some(c) =
                    char::from_u32(m.wparam as u32).filter(|&c| c >= ' ' && c != '\u{7f}')
                    && let Some(e) = self.model.path_edit.as_mut()
                {
                    e.type_in(c);
                    if let Some(rest) = e.at_end().then(|| goto::complete(&e.text)).flatten() {
                        e.offer(&rest);
                    }
                    win.invalidate();
                }
                Some(0)
            }
            WM_KEYDOWN if self.pick_key(win, m.vkey()) => Some(0),
            WM_CHAR if self.model.pick.as_ref().is_some_and(|p| p.typing) => {
                if let Some(c) = char::from_u32(m.wparam as u32)
                    && !matches!(c, '\r' | '\t' | '\u{1b}')
                    && let Some(p) = &mut self.model.pick
                {
                    p.type_in(|f| f.char(c, Some(win)));
                    win.invalidate();
                }
                Some(0)
            }
            WM_KEYDOWN if self.tree_key(win, m.vkey()) => Some(0),
            WM_KEYDOWN if self.shortcut(win, m.vkey()) => Some(0),
            WM_KEYDOWN if self.move_key(win, m.vkey()) => Some(0),
            WM_KEYDOWN if msg::key_down(VK_CONTROL) && m.vkey() == b'L' as u16 => {
                self.start_path_edit();
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN if m.vkey() == 0x73 => {
                // F4, as in Explorer.
                self.start_path_edit();
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN if msg::key_down(VK_CONTROL) => {
                let k = m.vkey();
                if k == b'T' as u16 {
                    let dir = self.model.cwd.clone();
                    self.navigate(win, |m| m.new_tab(dir, true));
                } else if k == b'W' as u16 {
                    let i = self.model.active;
                    self.close_tab(win, i);
                } else if k == b'C' as u16 && msg::key_down(VK_SHIFT) {
                    self.copy_paths(win);
                } else if k == b'C' as u16 || k == b'X' as u16 {
                    self.copy_selection(win, k == b'X' as u16);
                } else if k == VK_RETURN.0 {
                    self.ctrl_enter(win);
                } else if k == b'D' as u16 {
                    self.delete_selected(win, false);
                } else if k == b'H' as u16 && !self.model.desktop {
                    self.model.toggle_hidden();
                    win.invalidate();
                } else if k == b'N' as u16 && !msg::key_down(VK_SHIFT) {
                    self.new_window();
                } else if k == b'V' as u16 {
                    self.paste(win);
                } else if k == b'A' as u16 {
                    self.model.select_all();
                    win.invalidate();
                } else if k == b'Z' as u16 {
                    self.undo(win);
                } else if k == b'N' as u16 && msg::key_down(VK_SHIFT) {
                    self.navigate(win, Model::new_folder);
                } else if k == VK_TAB.0 {
                    let n = self.model.tabs.len();
                    let i = if msg::key_down(VK_SHIFT) {
                        (self.model.active + n - 1) % n
                    } else {
                        (self.model.active + 1) % n
                    };
                    self.navigate(win, |m| m.switch_tab(i));
                } else {
                    return None;
                }
                Some(0)
            }
            WM_MBUTTONUP => {
                // Middle click: a folder opens in a new tab behind this one; a tab closes.
                let (x, y) = Self::point(win, &m);
                match self.model.hit(Self::size(win), x, y) {
                    Some(Hit::Row(k)) => {
                        if let Some(e) = self.model.view.get(k).map(|&i| &self.model.entries[i])
                            && e.is_dir
                        {
                            let p = e.path.clone();
                            self.model.new_tab(p, false);
                            win.invalidate();
                        }
                    }
                    Some(Hit::Tab(i) | Hit::TabClose(i)) => self.close_tab(win, i),
                    Some(Hit::Side(i)) => {
                        if let Some(SideLine::Place(p)) = self.model.sidebar.get(i)
                            && self.model.offline_at(&p.path).is_none()
                        {
                            let p = p.path.clone();
                            self.model.new_tab(p, false);
                            win.invalidate();
                        }
                    }
                    Some(Hit::Crumb(i)) => {
                        let crumbs = self.model.crumbs(Self::size(win));
                        if let Some((_, p, _)) = crumbs.get(i) {
                            self.model.new_tab(p.clone(), false);
                            win.invalidate();
                        }
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_RETURN.0
                    && self.model.selected.is_none()
                    && self.model.deep.is_none()
                    && !self.model.query.trim().is_empty()
                    && self.model.archive_shown().is_some()
                {
                    self.model.search_archive();
                    win.invalidate();
                } else if k == VK_RETURN.0
                    && self.model.selected.is_none()
                    && self.model.deep.is_none()
                    && !self.model.query.trim().is_empty()
                    && !is_virtual(&self.model.cwd)
                {
                    // Enter after typing a filter: search the subfolders too.
                    let m = &mut self.model;
                    m.entries.clear();
                    m.deep = Some(deep::start(
                        win,
                        SEARCH_PROGRESS,
                        m.cwd.clone(),
                        m.query.trim().to_string(),
                        m.show_hidden,
                    ));
                    m.scroll = 0.0;
                    m.marked.clear();
                    m.refresh_view();
                    win.invalidate();
                } else if k == VK_RETURN.0 {
                    self.open_selected(win);
                } else if k == VK_BACK.0 && self.model.query.is_empty() {
                    // Up, as in XP; back, as in Windows 7 and later, by choice.
                    match self.model.options.back_key {
                        true => self.navigate(win, Model::go_back),
                        false => self.navigate(win, Model::go_up),
                    }
                } else if k == VK_F5.0 {
                    self.look_at_bin(win);
                    self.draw_afresh();
                    self.navigate(win, Model::refresh);
                } else if k == 0x2E {
                    // Delete: to the Recycle Bin, as in Explorer; Shift+Delete: for good,
                    // after Windows asks.
                    self.delete_selected(win, msg::key_down(VK_SHIFT));
                } else if k == 0x71 {
                    // F2: rename in place.
                    self.start_rename(win);
                } else if k == VK_ESCAPE.0 && self.model.deep.is_some() {
                    // Back from the search to the folder, the filter kept.
                    self.model.deep = None;
                    self.model.selected = None;
                    self.model.reload();
                    win.invalidate();
                } else if k == VK_ESCAPE.0 && self.model.query.is_empty() {
                    // What was cut stays after all.
                    if !self.model.cut.is_empty() {
                        self.model.cut.clear();
                        let _ = crow_win32::clipboard::set_text(win, "");
                        self.model.note = None;
                        win.invalidate();
                    }
                } else if k == VK_ESCAPE.0 {
                    self.model.query.clear();
                    self.model.view_again();
                    self.model.into_view = self.model.selected.is_some();
                    win.invalidate();
                } else {
                    return None;
                }
                Some(0)
            }
            // Ctrl+Space selects.
            WM_CHAR if m.wparam == 0x20 && msg::key_down(VK_CONTROL) => Some(0),
            WM_CHAR
                if self.model.options.jump
                    && !self.model.searching
                    && m.wparam > 0x20
                    && m.wparam != 0x7F =>
            {
                if let Some(c) = char::from_u32(m.wparam as u32) {
                    self.model.jump_by(c);
                    win.invalidate();
                }
                Some(0)
            }
            WM_CHAR => {
                let ch = m.wparam as u32;
                match ch {
                    0x08 if !self.model.query.is_empty() => {
                        self.model.query.pop();
                    }
                    // Space on a picture: a quick look at it.
                    0x20 if self.model.query.is_empty() && !self.model.searching => {
                        let picture = self
                            .model
                            .selected_entry()
                            .filter(|e| !e.is_dir && preview::is_image(&e.path))
                            .map(|e| e.path.clone());
                        if let Some(p) = picture {
                            self.view_picture(&p, true);
                            win.invalidate();
                        }
                        return Some(0);
                    }
                    c if c >= 0x20 && c != 0x7F => {
                        if let Some(c) = char::from_u32(c) {
                            self.model.query.push(c);
                        }
                    }
                    _ => return Some(0),
                }
                self.model.queried();
                win.invalidate();
                Some(0)
            }
            WM_CLOSE if self.remembers => {
                crow_ui::place::keep(win, CLASS);
                None
            }
            WM_ENDSESSION if self.remembers && m.wparam != 0 => {
                crow_ui::place::keep(win, CLASS);
                Some(0)
            }
            WM_DESTROY => {
                // The handler lets go of the file and its window while this one is there.
                self.rich = None;
                if !self.model.desktop {
                    self.keep_files(true);
                }
                self.drop_reg = None; // revokes the drop target while the window exists
                win.kill_timer(TIMER_RELOAD);
                win.kill_timer(TIMER_DEVICES);
                self.watch = None;
                self.menu = None;
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

/// What is never done to the folder that is shown: picked without a file (twice, perhaps),
/// such a command does nothing.
fn needs_a_file(id: usize) -> bool {
    [MI_DELETE, MI_PURGE, MI_RESTORE, MI_FORGET].contains(&id)
}

/// A menu's entry with a mark or without.
fn tick(id: usize, label: &str, checked: bool) -> menu::Entry {
    menu::Entry::Rich {
        id,
        glyph: ' ',
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    }
}

/// CrowShell Terminal in `dir` (next to this executable), or Windows PowerShell there.
/// `shell`: which shell, by Terminal's name for it ("cmd").
fn open_terminal(dir: &Path, shell: Option<&str>) -> crow_win32::Result<()> {
    let ours = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("crowshell-terminal.exe")))
        .filter(|p| p.is_file());
    // A trailing backslash ("C:\") would escape the closing quote: double it.
    let mut d = dir.display().to_string();
    if d.ends_with('\\') {
        d.push('\\');
    }
    let quoted = format!("\"{d}\"");
    match ours {
        Some(t) => {
            let args = format!("{} --cwd {quoted}", shell.unwrap_or_default());
            crow_win32::shell::run(&t.to_string_lossy(), args.trim())
        }
        None if shell.is_some() => crow_win32::shell::run_in(shell.unwrap_or_default(), "", dir),
        None => crow_win32::shell::run(
            "powershell.exe",
            &format!("-NoExit -Command Set-Location -LiteralPath {quoted}"),
        ),
    }
}

/// No program is known for a file: Windows would ask which, in a window of Explorer's.
fn nothing_opens(p: &Path) -> bool {
    let assoc = openwith::assoc_of(p);
    let program = matches!(
        assoc.as_str(),
        ".exe" | ".lnk" | ".url" | ".com" | ".bat" | ".cmd"
    );
    !program
        && (assoc.is_empty()
            || crow_win32::handlers::chosen(&assoc).is_none()
                && crow_win32::defaults::default_app(&assoc).is_none())
}

/// An archive that is shown as a folder.
fn opens_here(p: &Path) -> bool {
    archive::is_archive(p) && crow_win32::shell::opens_in_files(&p.to_string_lossy())
}

/// Opens a Files window on `dir` with an item in it selected.
pub fn reveal_in_files(dir: &Path, item: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(exe);
    if item.exists() && item != dir {
        c.arg("--select").arg(item);
    } else {
        c.arg(dir);
    }
    c.spawn()
        .map(drop)
        .map_err(|e| format!("Can't open Files: {e}"))
}

/// Creates the (hidden) context menu window and its mailbox.
fn create_menu() -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    use crow_win32::WindowKind;
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Files menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(menu::Menu::new(mailbox.clone())?))?;
    Ok((window, class, mailbox))
}

fn start_folder(arg: Option<&String>) -> PathBuf {
    let whole = |p: PathBuf| match (is_virtual(&p), std::env::current_dir()) {
        (false, Ok(here)) => PathBuf::from(pathbar::whole(&p.to_string_lossy(), &here)),
        _ => p,
    };
    // One far away is not looked at: it is read on a thread, and says so if it is no folder.
    arg.map(|a| whole(PathBuf::from(a)))
        .filter(|p| places::is_far(p) || p.is_dir() || is_virtual(p))
        .or_else(|| files::known_folder(Known::Profile).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

fn main() -> ExitCode {
    trace::mark("main");
    // Before anything touches the standard output this writes to.
    if std::env::args().skip(1).eq([aside::HELPER]) {
        let _ = dpi::enable_per_monitor_v2();
        let _com = crow_win32::com::init_ole().ok();
        return match aside::help() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    // An OLE apartment (a COM STA that drag and drop also works in).
    let _com = crow_win32::com::init_ole().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--desktop") => run_desktop(),
        // Run by the dock while Explorer is there, for when it is not.
        Some("--remember-desktop") => desk::remember_explorers(),
        Some("--snapshot-desktop-menu") => match args.get(1) {
            Some(path) => snapshot_desk_menu(path),
            None => {
                eprintln!("usage: crowshell-files --snapshot-desktop-menu out.png");
                return ExitCode::from(2);
            }
        },
        Some("--snapshot-desktop") => match args.get(1) {
            Some(path) => snapshot_desktop(path),
            None => {
                eprintln!("usage: crowshell-files --snapshot-desktop out.png");
                return ExitCode::from(2);
            }
        },
        Some("--snapshot") => match args.get(1) {
            Some(path) => snapshot(path, start_folder(args.get(2))),
            None => {
                eprintln!("usage: crowshell-files --snapshot out.png [folder]");
                return ExitCode::from(2);
            }
        },
        Some(copying::HELPER) => {
            let name = args.get(1).map(String::as_str).unwrap_or_default();
            return match copying::help(name) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        Some("--recycle") => {
            return match recycle(&args[1..]) {
                true => ExitCode::SUCCESS,
                false => ExitCode::FAILURE,
            };
        }
        Some("--snapshot-transfer") => match args.get(1..3) {
            Some([path, what]) => {
                let files: Vec<PathBuf> = args[3..].iter().map(PathBuf::from).collect();
                transfer::snapshot(path, what, &files)
            }
            _ => {
                eprintln!("usage: crowshell-files --snapshot-transfer out.png <what> [file]...");
                return ExitCode::from(2);
            }
        },
        Some("--shut-down") => shutdown::run(),
        Some("--snapshot-shut-down") if args.len() == 2 => shutdown::snapshot(&args[1]),
        // Run by the dock when a card with pictures was put in.
        Some("--import") if args.len() == 2 => import::run(&args[1]),
        Some("--import-phone") => import::phones(),
        Some("--pick") => run_pick(&args[1..]),
        Some("--open-with") => openwith::run(&args[1..]),
        Some("--snapshot-open-with") => openwith::snapshot(&args[1..]),
        Some("--snapshot-item-menu") if args.len() > 2 => item_menu::snapshot(&args[1], &args[2..]),
        Some("--properties") => props::run(&args[1..]),
        Some("--snapshot-properties") => props::snapshot(&args[1..]),
        // A disk image becomes a drive, which opens.
        Some("--mount") => mount(args.get(1).map(String::as_str).unwrap_or_default()),
        // The part of it that needs an administrator (a VHD).
        Some("--attach") => {
            let path = args.get(1).map(String::as_str).unwrap_or_default();
            let done = crow_win32::diskimage::attach(path, false);
            std::process::exit(crow_win32::elevated::code_of(&done) as i32);
        }
        // A folder with something in it selected.
        Some("--search") => run_searching(start_folder(args.get(1))),
        Some("--select") => {
            let item = args.get(1).map(PathBuf::from);
            let dir = item.as_deref().and_then(Path::parent);
            let dir = dir.map(|d| d.to_string_lossy().into_owned());
            run(start_folder(dir.as_ref()), item)
        }
        _ => run(start_folder(args.first()), None),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Renders the desktop's menu with its first submenu open, for design review.
fn snapshot_desk_menu(path: &str) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let mut m = desk_menu::DeskMenu::default();
    m.read_now();
    let ids = desk_menu::Ids {
        new_folder: MI_NEW_FOLDER,
        new_text: MI_NEW_TEXT,
        new_link: MI_NEW_LINK,
        paste: MI_PASTE,
        undo: MI_UNDO,
        refresh: MI_REFRESH,
        terminal: MI_TERMINAL,
        display: MI_DISPLAY,
        personalize: MI_PERSONALIZE,
        gadgets: MI_GADGETS,
    };
    let now = desk_menu::Now {
        icon: 48,
        icons: true,
        auto: false,
        can_paste: true,
        can_undo: false,
    };
    let entries = m.entries(&r, &ids, &now);
    // CROWSHELL_SNAPSHOT_OPEN=View: this submenu.
    let wanted = std::env::var("CROWSHELL_SNAPSHOT_OPEN").unwrap_or("Ghost Mode".into());
    let open = entries
        .iter()
        .rposition(|e| matches!(e, menu::Entry::Sub { label, .. } if *label == wanted))
        .or_else(|| {
            entries
                .iter()
                .position(|e| matches!(e, menu::Entry::Sub { .. }))
        });
    menu::snapshot_of(path, entries, open)
}

/// Renders the desktop of the main display to a PNG: wallpaper, icons (read synchronously).
fn snapshot_desktop(path: &str) -> crow_win32::Result<()> {
    let mon = crow_win32::monitor::primary().ok_or_else(crow_win32::Error::empty)?;
    let d = dpi::system_dpi();
    // CROWSHELL_SNAPSHOT_DESKTOP: another folder than the user's desktop.
    let start = std::env::var_os("CROWSHELL_SNAPSHOT_DESKTOP")
        .or_else(|| files::known_folder(Known::Desktop).map(Into::into))
        .map(PathBuf::from)
        .ok_or_else(crow_win32::Error::empty)?;
    let mut m = Model::new(start.clone())?;
    m.desktop = true;
    m.mode = ViewMode::Medium;
    m.open_dir(start, false);
    let mut all = crow_win32::monitor::all();
    all.sort_by_key(|(_, main)| !main);
    let mm = all
        .iter()
        .map(|(x, _)| x.monitor)
        .reduce(|a, b| crow_win32::PxRect {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
        .unwrap_or(mon.monitor);
    m.lay_desk(mm, &all, d);
    m.wall = desktop::wallpaper_image(&m.renderer, mm, d);
    let px = dpi::to_px(m.desk.icon, d) as u32;
    let paths: Vec<String> = m
        .view
        .iter()
        .map(|&i| m.entries[i].path.to_string_lossy().into_owned())
        .collect();
    for p in paths {
        let t = files::thumbnail(&p, px);
        m.pending.insert(p.clone());
        m.add_thumb(p, t);
    }
    if m.view.len() > 2 {
        m.select_only(1);
    }
    // CROWSHELL_SNAPSHOT_RENAME: this item's name being changed (as it starts), or with
    // CROWSHELL_SNAPSHOT_RENAME_TEXT, that typed over it.
    if let Ok(name) = std::env::var("CROWSHELL_SNAPSHOT_RENAME") {
        let k = (0..m.view.len()).find(|&k| m.entries[m.view[k]].name == name);
        if let Some(k) = k {
            m.select_only(k);
            let e = &m.entries[m.view[k]];
            let mut r = m.renaming(e.path.clone(), e.is_dir);
            if let Ok(t) = std::env::var("CROWSHELL_SNAPSHOT_RENAME_TEXT") {
                r.edit.insert(&t);
            }
            // Enter was pressed.
            r.sure();
            m.rename = Some(r);
        }
    }
    // CROWSHELL_SNAPSHOT_NOTE: what went wrong with item 1.
    if let Ok(t) = std::env::var("CROWSHELL_SNAPSHOT_NOTE") {
        m.note = Some((t, true));
    }
    let (pw, ph) = (mm.width() as u32, mm.height() as u32);
    m.renderer.snapshot(pw, ph, d, path, |c| m.draw(c))?;
    println!("desktop snapshot {path}: {} icons", m.view.len());
    Ok(())
}

/// The desktop: one per session, on the main display, below every window.
fn run_desktop() -> crow_win32::Result<()> {
    let measure = measure::Measure::wanted();
    let _only = if measure.is_none() {
        if crow_win32::Hwnd::find_by_class(desktop::CLASS).is_some() {
            return Ok(());
        }
        // One at a time: the dock can ask twice in a row, or while the last one is closing.
        let only = crow_win32::process::Only::one("Local\\CrowShell.Desktop", 3000);
        if only.is_none() {
            return Ok(());
        }
        only
    } else {
        None
    };
    if measure.is_none() {
        let _ = std::thread::Builder::new()
            .name("tidy".into())
            .spawn(archive::tidy);
    }
    let start = files::known_folder(Known::Desktop)
        .map(PathBuf::from)
        .ok_or_else(crow_win32::Error::empty)?;
    let alone = measure.is_some() || crow_win32::taskbar::primary().is_none();
    let name = match measure {
        Some(_) => measure::CLASS,
        None => desktop::CLASS,
    };
    let class = WindowClass::register_with(name, true)?;
    // From the bottom up: the wallpapers, the windows wallpaper apps look for, the icons.
    let host = if alone && measure.is_none() {
        crow_win32::desktop_host::Host::start()
            .inspect_err(|e| eprintln!("no place for wallpaper apps: {e}"))
            .ok()
    } else {
        None
    };
    trace::mark("place for wallpaper apps");
    let walls = match alone {
        true => Some(desktop::Walls::new(measure.is_some())?),
        false => None,
    };
    let opts = WindowOptions {
        title: "Desktop".into(),
        kind: if alone {
            crow_win32::WindowKind::DesktopIcons
        } else {
            crow_win32::WindowKind::Desktop
        },
        width_dips: 800.0,
        height_dips: 600.0,
        no_redirection_bitmap: false,
    };
    trace::mark("wallpaper windows");
    let model = Model::of_desktop(start, alone)?;
    trace::mark("model");
    let measured = measure.is_some();
    let mut app = App::new(model, None);
    app.walls = walls;
    app.measure = measure;
    let window = Window::create(&class, &opts, Box::new(app))?;
    if let Some(h) = &host {
        window.win().keep_above(h.window());
    }
    // Drawn before it is seen.
    window.win().hwnd().ask(measure::PAINT, 5000);
    window.show();
    if measured {
        window.win().set_timer(measure::TIMER, measure::SETTLE_MS);
    }
    if let (Some(_), Some(r)) = (&host, window.win().hwnd().rect()) {
        window.win().place(r, false);
    }
    if alone && !measured {
        crow_win32::desktop_host::announce();
    }
    trace::mark("windows made");
    if !measured {
        // The supervisor waits for it.
        crow_win32::signal::Signal::raise_named("Local\\CrowShell.Desktop.Shown");
        use crow_win32::procs::{Priority, set_priority};
        let _ = set_priority(std::process::id(), Priority::Normal);
    }
    msg::run_message_loop();
    drop(window); // and the wallpapers
    drop(host);
    transfer::finish();
    Ok(())
}

fn run(start: PathBuf, select: Option<PathBuf>) -> crow_win32::Result<()> {
    WINDOW.store(true, Relaxed);
    let mut model = Model::new(start)?;
    if let Some(item) = select {
        model.select_path(&item);
    }
    show(CLASS, model, (1120.0, 700.0))
}

/// A window whose filter field has the keyboard (Win+F, as in Windows 7): what is typed
/// filters the folder, Enter looks in every folder below it too.
fn run_searching(start: PathBuf) -> crow_win32::Result<()> {
    WINDOW.store(true, Relaxed);
    let mut model = Model::new(start)?;
    model.begin_search();
    show(CLASS, model, (1120.0, 700.0))
}

/// The letter of a drive's root: "E:\\".
fn drive_letter(p: &Path) -> Option<char> {
    let s = p.to_string_lossy();
    let mut c = s.chars();
    match (c.next(), c.next(), c.next(), c.next()) {
        (Some(l), Some(':'), None | Some('\\'), None) if l.is_ascii_alphabetic() => {
            Some(l.to_ascii_uppercase())
        }
        _ => None,
    }
}

/// Makes a disk image a drive (unless it is one already), and shows that; or the image,
/// with why it can't be.
fn mount(path: &str) -> crow_win32::Result<()> {
    use crow_win32::{diskimage, elevated, elevation};
    use std::time::Duration;
    let drive = || -> crow_win32::Result<Option<char>> {
        if let Some(c) = diskimage::letters(path, Duration::ZERO).first() {
            return Ok(Some(*c));
        }
        let done = diskimage::attach(path, false).or_else(|e| {
            // A VHD is for administrators.
            if diskimage::is_disc(path) || !elevation::denied(&e) {
                return Err(e);
            }
            let program = elevated::this()?;
            elevated::run(&program, &format!("--attach \"{path}\"")).and_then(elevated::error_of)
        });
        done?;
        let letters = diskimage::letters(path, Duration::from_secs(8));
        Ok(letters.first().copied())
    };
    let image = PathBuf::from(path);
    let note = match drive() {
        Ok(Some(c)) => return run(PathBuf::from(format!("{c}:\\")), None),
        Ok(None) => "It is there, but Windows gave it no letter: Manage > Disks shows it".into(),
        Err(e) if elevated::cancelled(&e) => return Ok(()),
        Err(e) => format!("It can't be opened: {}", e.message().trim_end()),
    };
    let folder = image.parent().map(Path::to_path_buf);
    let mut model = Model::new(folder.unwrap_or_else(|| start_folder(None)))?;
    model.select_path(&image);
    model.note = Some((note, true));
    show(CLASS, model, (1120.0, 700.0))
}

/// A window to choose files in for another app.
fn run_pick(args: &[String]) -> crow_win32::Result<()> {
    let Some(pick) = pick::Pick::parse(args, &Renderer::new()?) else {
        eprintln!(
            "usage: crowshell-files --pick folder|file|files|save [--title text] [--start path] \
             [--name name] [--filter \"Pictures|*.jpg;*.png|All files|*\"]"
        );
        return Ok(());
    };
    show(PICK_CLASS, pick_model(pick)?, (980.0, 640.0))
}

fn pick_model(pick: pick::Pick) -> crow_render::Result<Model> {
    let start = pick.folder();
    let start = start.map(|p| p.to_string_lossy().into_owned());
    let mut model = Model::new(start_folder(start.as_ref()))?;
    let cwd = model.cwd.clone();
    model.pick = Some(pick);
    model.open_dir(cwd, false);
    Ok(model)
}

/// Opens a window and runs it until it is closed.
fn show(class: &str, model: Model, size: (f32, f32)) -> crow_win32::Result<()> {
    let class = WindowClass::register_with(class, true)?;
    let opts = WindowOptions {
        title: "Files".into(),
        kind: Default::default(),
        width_dips: size.0,
        height_dips: size.1,
        no_redirection_bitmap: false,
    };
    let caption = Caption::new(&model.renderer, BAR_Y)?;
    let mut app = App::new(model, Some(caption));
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing; without one, not at all.
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    // As the last one was, where it was.
    let remembers = app.model.pick.is_none();
    app.remembers = remembers;
    app.model.preview_on = remembers && app.model.options.preview;
    let window = Window::create(&class, &opts, Box::new(app))?;
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None if remembers => crow_ui::place::show(&window, CLASS),
        None => window.show(),
    }
    msg::run_message_loop();
    drop(window);
    transfer::finish();
    Ok(())
}

/// Moves files to the Recycle Bin, for another app: whether all of them went.
fn recycle(args: &[String]) -> bool {
    let items = crow_win32::filesapp::paths_of(args);
    let label = match items.as_slice() {
        [one] => fileops::file_name(one),
        all => format!("{} items", all.len()),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let task = transfer::Task {
        what: transfer::What::Recycle,
        items,
        dest: None,
    };
    transfer::submit(task, label, move |o| {
        let _ = tx.send(!o.stopped && o.skipped == 0);
    });
    transfer::finish();
    acts::bin_changed();
    rx.recv().unwrap_or(false)
}

/// Renders the window offscreen for design review.
fn snapshot(path: &str, start: PathBuf) -> crow_win32::Result<()> {
    // CROWSHELL_SNAPSHOT_PICK="save --name a.png": choosing files for another app.
    let mut m = match std::env::var("CROWSHELL_SNAPSHOT_PICK") {
        Ok(v) => {
            let mut args: Vec<String> = v.split(' ').map(str::to_string).collect();
            args.extend(["--start".into(), start.to_string_lossy().into_owned()]);
            match pick::Pick::parse(&args, &Renderer::new()?) {
                Some(p) => pick_model(p)?,
                None => Model::new(start)?,
            }
        }
        Err(_) => Model::new(start)?,
    };
    m.opaque = true;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = crow_ui::snapshot_size((1120.0, 700.0));
    // CROWSHELL_SNAPSHOT_OPTIONS="view = Tiles; group = Type": how the folder is shown.
    let options = std::env::var("CROWSHELL_SNAPSHOT_OPTIONS").unwrap_or_default();
    m.options = Options::parse(&options.replace(';', "\n"));
    m.mode = m.options.view;
    // With the tree: opened down to the folder shown (with "Expand to open folder"), read here;
    // CROWSHELL_SNAPSHOT_TREE=keys: the keys are in it.
    if m.options.tree {
        m.tree_now();
        if let Some(n) = m.tree.reveal.take()
            && let Some(i) = m.line_of(&n)
        {
            m.tree.cursor = Some(n);
            m.side_into_view(size, i);
        }
        m.tree.keys = std::env::var("CROWSHELL_SNAPSHOT_TREE").is_ok_and(|v| v == "keys");
    }
    m.refresh_view();
    m.want_facts(size);
    let px = dpi::to_px(m.mode.thumb(), d) as u32;
    for p in m.wanted_thumbs(size) {
        m.pending.insert(p.clone());
        let t = files::thumbnail(&p, px);
        m.add_thumb(p, t);
    }
    m.ensure_icons(size, d, Duration::MAX);
    // CROWSHELL_SNAPSHOT_PATH_EDIT=1: the path bar in edit mode, all selected; any other
    // value: that text with the caret at its end.
    if let Ok(v) = std::env::var("CROWSHELL_SNAPSHOT_PATH_EDIT") {
        let mut e = pathbar::PathEdit::new(m.cwd.to_string_lossy().into_owned());
        if v != "1" {
            e.insert(&v);
        }
        m.path_edit = Some(e);
    }
    // CROWSHELL_SNAPSHOT_TYPED="C:\a|D:\b": what was typed into the path bar before, the
    // list open on the second line.
    if let Ok(v) = std::env::var("CROWSHELL_SNAPSHOT_TYPED") {
        m.typed.list = v.split('|').map(String::from).collect();
        let at = m.typed.list.len().min(2) - 1;
        m.typed.at = Some(at);
        m.path_edit = Some(pathbar::PathEdit::new(m.typed.list[at].clone()));
    }
    if std::env::var_os("CROWSHELL_SNAPSHOT_GRID").is_some() {
        let name = std::env::var("CROWSHELL_SNAPSHOT_GRID").unwrap_or_default();
        let mut all = ViewMode::ALL.into_iter();
        m.mode = all.find(|v| v.title() == name).unwrap_or(ViewMode::Medium);
        m.refresh_view();
        let px = dpi::to_px(m.mode.thumb(), d) as u32;
        for p in m.wanted_thumbs(size) {
            m.pending.insert(p.clone());
            let t = files::thumbnail(&p, px);
            m.add_thumb(p, t);
        }
    }
    if std::env::var_os("CROWSHELL_SNAPSHOT_ANALYZE").is_some() {
        m.disk_mode = true;
        let Some(tree) = analyze::scan_blocking(&m.cwd) else {
            eprintln!("scan of {} failed", m.cwd.display());
            return Ok(());
        };
        println!(
            "analyze {}: {} nodes ({} MiB tree), {} files, {} bytes in {:.2} s",
            m.cwd.display(),
            tree.nodes.len(),
            tree.heap_bytes() / 1_048_576,
            tree.nodes[0].files,
            tree.nodes[0].size,
            tree.elapsed.as_secs_f64()
        );
        let mut a = analyze_view::Analysis::finished(tree, &m.renderer)?;
        a.select_largest_file();
        m.analysis = Some(a);
    } else if m.view.len() > 3 {
        m.selected = Some(2);
        m.hover = Some(Hit::Row(4));
        m.update_preview(d);
    }
    // CROWSHELL_SNAPSHOT_FIELDS=n: the details strip of item n (with "Details strip = yes" in
    // CROWSHELL_SNAPSHOT_OPTIONS), "n-m" of items n to m; _FIELD_EDIT=k: its field k typed
    // into, _FIELD_TEXT: that typed; _FIELD_HOVER=k: the mouse over field k ("k*n": star n).
    if let Ok(v) = std::env::var("CROWSHELL_SNAPSHOT_FIELDS") {
        let (from, to) = v.split_once('-').unwrap_or((&v, &v));
        let last = m.view.len().saturating_sub(1);
        let (from, to): (usize, usize) = (
            from.parse::<usize>().unwrap_or(0).min(last),
            to.parse::<usize>().unwrap_or(0).min(last),
        );
        m.selected = Some(from);
        m.hover = None;
        if to > from {
            for k in from..=to {
                if let Some(p) = m.path_at(k).cloned() {
                    m.marked.insert(p);
                }
            }
        }
        if let Some((key, path)) = m.update_preview(d) {
            let t = files::thumbnail(&path, dpi::to_px(preview::THUMB, d) as u32);
            m.set_preview_thumb(&key, t);
        }
        m.update_fields();
        let number = |name: &str| std::env::var(name).ok()?.parse::<usize>().ok();
        if let Some(k) = number("CROWSHELL_SNAPSHOT_FIELD_EDIT")
            && m.fields.edit(k)
            && let Ok(t) = std::env::var("CROWSHELL_SNAPSHOT_FIELD_TEXT")
            && let Some(e) = m.fields.editing.as_mut()
        {
            e.edit.insert(&t);
        }
        if let Ok(h) = std::env::var("CROWSHELL_SNAPSHOT_FIELD_HOVER") {
            m.hover = match h.split_once('*') {
                Some((k, n)) => k
                    .parse()
                    .ok()
                    .zip(n.parse().ok())
                    .map(|(k, n)| Hit::Star(k, n)),
                None => h.parse().ok().map(Hit::Field),
            };
        }
        println!("fields: {:#?}", m.fields.list);
    }
    // CROWSHELL_SNAPSHOT_TABS: two more tabs (Downloads, Pictures) behind this one.
    if std::env::var_os("CROWSHELL_SNAPSHOT_TABS").is_some() {
        for k in [Known::Pictures, Known::Downloads] {
            if let Some(p) = files::known_folder(k) {
                m.new_tab(PathBuf::from(p), false);
            }
        }
    }
    // CROWSHELL_SNAPSHOT_PREVIEW=n: the preview pane for item n, with its thumbnail.
    if let Some(k) = std::env::var("CROWSHELL_SNAPSHOT_PREVIEW")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        m.preview_on = true;
        m.selected = Some(k.min(m.view.len().saturating_sub(1)));
        if let Some((key, path)) = m.update_preview(d) {
            let t = files::thumbnail(&path, dpi::to_px(preview::THUMB, d) as u32);
            m.set_preview_thumb(&key, t);
        }
        // What Windows' preview handler shows of it, where it has one.
        let a = preview::rich_area(m.preview_rect(size));
        let (pw, ph) = (
            dpi::to_px(a.w - 2.0 * preview::INSET, d),
            dpi::to_px(a.h - 2.0 * preview::INSET, d),
        );
        let picture = m.preview.as_ref().and_then(|p| {
            let h = p.handler?;
            crow_win32::previewhost::picture(&p.path, h, pw, ph, rich::COLORS)
        });
        let image = picture.and_then(|b| {
            let px = Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            };
            m.renderer.image_from_pixels(&px, d as f32).ok()
        });
        if let Some(p) = &mut m.preview {
            p.rich_picture = image;
        }
    }
    // CROWSHELL_SNAPSHOT_PINS: two pinned folders (shown, not saved).
    if std::env::var_os("CROWSHELL_SNAPSHOT_PINS").is_some() {
        m.pins = [Known::Desktop, Known::Documents]
            .into_iter()
            .filter_map(files::known_folder)
            .map(PathBuf::from)
            .collect();
        m.build_sidebar();
    }
    // CROWSHELL_SNAPSHOT_SEARCH=words: the results of searching the folder and its subfolders.
    if let Ok(q) = std::env::var("CROWSHELL_SNAPSHOT_SEARCH") {
        let found = deep::search_now(&m.cwd, &q);
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        m.query = q.clone();
        *m.entries = found;
        m.deep = Some(deep::Search::finished(m.cwd.clone(), q, rx));
        m.refresh_view();
    }
    // CROWSHELL_SNAPSHOT_SELECT: items 1 to 3 selected, item 1 cut, item 5 being renamed.
    if std::env::var_os("CROWSHELL_SNAPSHOT_SELECT").is_some() && m.view.len() > 5 {
        m.select_only(1);
        m.extend_to(3);
        if let Some(p) = m.path_at(1).cloned() {
            m.cut.insert(p);
        }
        if let Some(p) = m.path_at(5).cloned() {
            let name = fileops::file_name(&p);
            let mut r = rename::Rename::new(p, name);
            // CROWSHELL_SNAPSHOT_RENAME_TEXT: that was typed, and Enter.
            if let Ok(t) = std::env::var("CROWSHELL_SNAPSHOT_RENAME_TEXT") {
                r.edit.insert(&t);
                r.sure();
            }
            m.rename = Some(r);
        }
        // A drag from elsewhere over the first folder.
        m.drop_hover = m.path_at(0).cloned();
        m.hover = None;
    }
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    m.renderer.snapshot(w, h, d, path, |c| m.draw(c))?;
    println!(
        "files snapshot {path}: {} in {}",
        m.view.len(),
        m.cwd.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_they_are() {
        let read = |s: &str| String::from_utf16(&utf16(s)).unwrap();
        assert_eq!(read("cod\u{202E}fdp.exe"), "codfdp.exe");
        assert_eq!(
            read("\u{5D0}\u{5D1} \u{1F600}.txt"),
            "\u{5D0}\u{5D1} \u{1F600}.txt"
        );
    }

    #[test]
    fn the_toolbar_fits_the_window() {
        // As it always was, with room enough.
        let wide = 1120.0 - M - SIDEBAR_W - M;
        assert_eq!(toolbar(wide), (7, wide - 284.0 - 10.0 - 230.0, 230.0));
        for room in (250..1600).map(|w| w as f32) {
            let (n, path, filter) = toolbar(room);
            assert!((3..=7).contains(&n));
            assert!(path >= 60.0 && (45.0..=230.0).contains(&filter), "{room}");
            let all = n as f32 * 40.0 + 4.0 + path + 10.0 + filter;
            assert!((all - room).abs() < 0.1, "{room}: {all}");
        }
        assert!(toolbar(0.0).1 >= 0.0);
    }

    #[test]
    fn the_folder_shown_is_never_deleted_by_its_own_menu() {
        assert!(needs_a_file(MI_DELETE) && needs_a_file(MI_PURGE));
        assert!(!needs_a_file(MI_PASTE) && !needs_a_file(MI_PROPERTIES));
    }

    /// A window that is never shown: made, told a few things, and closed.
    #[test]
    fn a_window_lives_and_dies() {
        let _com = crow_win32::com::init_ole().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-window-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let class = WindowClass::register_with("CrowShell.Files.Test", true).unwrap();
        let opts = WindowOptions {
            title: "Files test".into(),
            kind: Default::default(),
            width_dips: 800.0,
            height_dips: 600.0,
            no_redirection_bitmap: false,
        };
        let app = App::new(Model::new(dir.clone()).unwrap(), None);
        let w = Window::create(&class, &opts, Box::new(app)).unwrap();
        let win = w.win();
        // Over the folder, a click on it, and all columns found out.
        let at = |x: isize, y: isize| y << 16 | x;
        win.post(WM_MOUSEMOVE, 0, at(300, 150));
        win.post(WM_LBUTTONDOWN, 1, at(300, 150));
        win.post(WM_LBUTTONUP, 0, at(300, 150));
        win.post(FACTS_READY, 0, 0);
        win.post(FOLDER_CHANGED, 0, 0);
        win.post(WM_CLOSE, 0, 0);
        msg::run_message_loop();
        drop(w);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drives_come_and_go_in_the_sidebar() {
        let here = std::env::temp_dir();
        let root = here.ancestors().last().unwrap().display().to_string();
        let drive = |root: &str| files::Drive {
            root: root.into(),
            label: String::new(),
            free: Some(1),
            total: Some(2),
        };
        let mut m = Model::new(here).unwrap();
        m.set_drives(vec![drive(&root)]);
        let lines = m.sidebar.len();
        // Another drive comes, and goes again: the folder shown stays.
        assert!(!m.set_drives(vec![drive(&root), drive("?:\\")]));
        assert_eq!(m.sidebar.len(), lines + 1);
        assert!(!m.set_drives(vec![drive(&root)]));
        assert_eq!(m.sidebar.len(), lines);
        // The drive of the folder shown goes.
        assert!(m.set_drives(Vec::new()));
        assert_eq!(m.sidebar.len(), lines - 1);
    }
}
