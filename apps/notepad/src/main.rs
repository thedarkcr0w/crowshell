//! CrowShell Notepad: plain text. Tabs, files of any size (they are read and written on
//! workers, and only what is in the window is ever laid out), find and replace with patterns,
//! and nothing is lost: what is not saved is kept, also when the PC goes off, and is there
//! again the next time.
//!
//! Keys: Ctrl+N/T new tab, Ctrl+O open, Ctrl+S save, Ctrl+Shift+S save as, Ctrl+W close the
//! tab, Ctrl+Tab the next one, Ctrl+F find, Ctrl+H replace, F3 next, Ctrl+G go to a line,
//! Ctrl+Z/Y undo and redo, F5 the time and date, Ctrl+wheel or Ctrl+plus and minus the size
//! of the text, Alt+Z wrap, Ctrl+Shift+T the tab closed last, Alt+F, E and V the menus. A file
//! that begins with .LOG gets the time and date at its end when it is opened.
//!
//! ```text
//! crowshell-notepad [file ...]                     # in the window that is open, if one is
//! crowshell-notepad --snapshot out.png [file]      # a picture of it, without a window
//! ```
//! `CROWSHELL_SNAPSHOT_FIND=text` opens the find bar, `CROWSHELL_SNAPSHOT_NUMBERS=1` shows
//! line numbers, `CROWSHELL_SNAPSHOT_LINE=n` goes to a line, `CROWSHELL_SNAPSHOT_SPELL=1` checks
//! the spelling.
//!
//! Known gaps: no dragging of selected text; a line longer than 4 KB is shown in stretches of
//! that length.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod doc;
mod file;
mod find;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
mod session;
mod spell;
mod text;
mod view;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime};

use crow_render::{Backend, Color, Rect, Renderer};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, MUTED, RED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::msg::*;
use crow_win32::process::Only;
use crow_win32::{Hwnd, console, dpi};

use doc::{Doc, How, State};
use file::{Encoding, Eol, Failed, Loaded};
use find::{Finder, Found, Query};
use spell::{Answer, Speller};
use view::View;

const CLASS: &str = "CrowShell.Notepad";
const CLASS_ADMIN: &str = "CrowShell.Notepad.Admin";
/// The registered message that files were left to be opened ([`session::ask`]).
const OPEN: &str = "CrowShell.Notepad.Open";
const SIZE: (f32, f32) = (920.0, 680.0);

const TITLE_H: f32 = 42.0;
const BAR_H: f32 = 36.0;
const STATUS_H: f32 = 28.0;

// What is where.
const TAB: u16 = 1;
const TAB_X: u16 = 2;
const NEW: Id = (3, 0);
const MENU: u16 = 4;
const EDITOR: Id = (5, 0);
const SCROLL: Id = (6, 0);
const ACROSS: Id = (7, 0);
const FIND: Id = (8, 0);
const WITH: Id = (9, 0);
const FIND_BTN: u16 = 10;
const STATUS: u16 = 11;
const ASK: u16 = 12;
const LINE: Id = (13, 0);
const BANNER: u16 = 14;
const TOOL: u16 = 15;

// Menu entries.
const M_NEW: usize = 1;
const M_OPEN: usize = 2;
const M_SAVE: usize = 3;
const M_SAVE_AS: usize = 4;
const M_CLOSE: usize = 5;
const M_EXIT: usize = 6;
const M_SAVE_ALL: usize = 7;
const M_SHOW: usize = 8;
const M_PRINT: usize = 9;
const M_UNDO: usize = 10;
const M_REDO: usize = 11;
const M_CUT: usize = 12;
const M_COPY: usize = 13;
const M_PASTE: usize = 14;
const M_DELETE: usize = 15;
const M_FIND: usize = 16;
const M_REPLACE: usize = 17;
const M_GOTO: usize = 18;
const M_ALL: usize = 19;
const M_DATE: usize = 20;
const M_WRAP: usize = 30;
const M_NUMBERS: usize = 31;
const M_BIGGER: usize = 32;
const M_SMALLER: usize = 33;
const M_NORMAL: usize = 34;
const M_SPELL: usize = 35;
const M_ADD: usize = 36;
const M_IGNORE: usize = 37;
const M_LANGUAGE: usize = 40;
const M_INSTEAD: usize = 60;
const M_REOPEN: usize = 38;
const M_FONT: usize = 80;
const M_RECENT: usize = 100;
const M_ENCODING: usize = 200;
const M_EOL: usize = 220;

/// Keeping what is not saved, a moment after the last change.
const T_STORE: usize = 1;
const STORE_MS: u32 = 1200;
const T_BLINK: usize = 2;
const BLINK_MS: u32 = 530;
/// The caret stops blinking after a while, and stays.
const BLINKS: u32 = 12;
/// Scrolling while a selection is dragged past the edge.
const T_DRAG: usize = 3;
const T_NOTE: usize = 4;

/// What workers send back.
enum Done {
    /// A file was read (or not: whether it is not there, and why); whether it was what was
    /// kept of it, and then when its own file was written.
    Loaded(
        u64,
        Result<Loaded, (bool, String)>,
        bool,
        Option<SystemTime>,
    ),
    /// When a file was written, as it was looked at.
    Stamp(u64, PathBuf, Option<SystemTime>),
    Saved(u64, PathBuf, u64, Result<Option<SystemTime>, Failed>),
    Open(Vec<PathBuf>),
    SaveTo(u64, Option<PathBuf>, bool),
    Found(u64, u64, Found, Go),
    NotKept(String),
}

/// Why something was searched for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Go {
    /// Typing it: the first from where the selection starts.
    Type,
    Next,
    Back,
    /// Only to count.
    Count,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    Text,
    Find,
    With,
    Line,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    None,
    /// Selecting, by what was pressed on: a character, a word or a line.
    Select(Grain),
    Scroll(f32),
    Across(f32),
    Field(Focus),
    Tab(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Grain {
    Char,
    Word,
    Line,
}

#[derive(Default)]
struct FindBar {
    open: bool,
    replace: bool,
    field: Field,
    with: Field,
    case: bool,
    word: bool,
    regex: bool,
    found: Option<Found>,
    /// What is wrong with the pattern.
    wrong: Option<&'static str>,
    finder: Option<Finder>,
}

/// A wrong word: its place, where its menu goes, what it could be.
type Wrong = (Range<usize>, (f32, f32), Vec<String>);

struct Notepad {
    view: View,
    docs: Vec<Doc>,
    active: usize,
    next_id: u64,
    recent: Vec<PathBuf>,
    /// The files of tabs that were closed, the last one last.
    closed: Vec<PathBuf>,
    /// Tabs of files that were just opened, and were not open the last time.
    opened: Vec<u64>,
    dir: Option<PathBuf>,
    seq: u64,
    opening: Vec<PathBuf>,
    /// The other instances' message.
    open_msg: u32,
    done: (Sender<Done>, Receiver<Done>),
    focus: Focus,
    focused: bool,
    blink: u32,
    caret_on: bool,
    drag: Drag,
    /// What was selected when a drag began.
    origin: Range<usize>,
    find: FindBar,
    line: Option<Field>,
    /// The tab that is asked about.
    ask: Option<u64>,
    /// Close the tab once it is saved.
    closing: Option<u64>,
    /// The tabs whose files are being written, and what is to be written after that.
    saving: Vec<u64>,
    again: Vec<(u64, PathBuf)>,
    /// It was said that what is not saved can't be kept.
    warned: bool,
    /// Words are looked up.
    speller: Option<Speller>,
    /// They were the last time, in this language.
    spell_at_start: Option<String>,
    /// The last thing that happened to the text was typing.
    typing: bool,
    /// The word that was right-clicked.
    wrong: Option<Wrong>,
    /// Something to say in the status bar.
    note: Option<(String, bool)>,
    search: Arc<AtomicU64>,
    vbar: Rect,
    hbar: Rect,
    tabs: Vec<Rect>,
    tab_scroll: f32,
    title: String,
    /// It was closed, and everything was kept.
    kept: bool,
}

/// The fonts to choose from: those that are there.
const FONTS: [&str; 14] = [
    "Cascadia Mono",
    "Cascadia Code",
    "Consolas",
    "Courier New",
    "Lucida Console",
    "Segoe UI",
    "Arial",
    "Calibri",
    "Cambria",
    "Comic Sans MS",
    "Georgia",
    "Tahoma",
    "Times New Roman",
    "Verdana",
];

fn now() -> String {
    let t = crow_win32::clock::now();
    let [time, date] = [t.time_short(), t.date_short()].map(|v| String::from_utf16_lossy(&v));
    format!("{time} {date}")
}

/// A diary, as Notepad always kept them: a file that begins with ".LOG" goes on with the time
/// and date, and the caret after that.
/// Whether a file can be looked at on the window's thread: of a network share that is gone, a
/// drive that sleeps or a stick being pulled out Windows says nothing for 20 s and more.
fn near(p: &Path) -> bool {
    crow_win32::files::is_on_fixed_drive(&p.to_string_lossy())
}

/// Whether a file that could not be read is not there, so that it is a new one by that name:
/// its folder is there and doesn't have it (`ERROR_FILE_NOT_FOUND`). A share that can't be
/// reached, or a folder that is not there (a stick that was pulled out), Rust takes for "not
/// found" too: that file may well be there, and is not written over by an empty one.
fn not_there(e: &std::io::Error) -> bool {
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND)
}

fn log_entry(d: &mut Doc) {
    let n = d.text.len();
    let first = d.text.slice(0..d.text.floor(n.min(6)));
    if first.lines().next() != Some(".LOG") {
        return;
    }
    let eol = d.eol.typed();
    let last = d.text.slice(d.text.floor(n - n.min(2))..n);
    let gap = if last.ends_with('\n') { "" } else { eol };
    d.edit(n..n, &format!("{gap}{}{eol}", now()), How::Other);
    let n = d.text.len();
    d.select(n..n);
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", group(n), if n == 1 { one } else { many })
}

/// 1234567 as 1,234,567.
fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn item(id: usize, glyph: char, label: &str) -> Entry {
    Entry::Item {
        id,
        glyph,
        label: label.into(),
        danger: false,
    }
}

fn maybe(id: usize, glyph: char, label: &str, enabled: bool) -> Entry {
    Entry::Rich {
        id,
        glyph,
        picture: None,
        label: label.into(),
        checked: false,
        enabled,
    }
}

fn choice(id: usize, label: &str, checked: bool) -> Entry {
    Entry::Rich {
        id,
        glyph: ' ',
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    }
}

impl Notepad {
    fn new(r: &Renderer, dir: Option<PathBuf>, opening: Vec<PathBuf>) -> crow_win32::Result<Self> {
        let s = dir
            .as_deref()
            .map(session::Session::load)
            .unwrap_or_default();
        let mut view = View::new(r)?;
        view.wrap = s.wrap;
        view.numbers = s.numbers;
        if s.size != view.size {
            view.set_size(r, s.size);
        }
        if let Some(f) = s.font.as_deref().filter(|f| r.has_font(f)) {
            view.set_font(r, f);
        }
        let mut n = Self {
            view,
            docs: Vec::new(),
            active: 0,
            next_id: s.tabs.iter().map(|t| t.id).max().unwrap_or(0) + 1,
            recent: s.recent,
            closed: Vec::new(),
            opened: Vec::new(),
            dir,
            seq: 1,
            opening,
            open_msg: 0,
            done: channel(),
            focus: Focus::Text,
            focused: true,
            blink: 0,
            caret_on: true,
            drag: Drag::None,
            origin: 0..0,
            find: FindBar::default(),
            line: None,
            ask: None,
            closing: None,
            saving: Vec::new(),
            again: Vec::new(),
            warned: false,
            speller: None,
            spell_at_start: s.spell,
            typing: false,
            wrong: None,
            note: None,
            search: Arc::new(AtomicU64::new(1)),
            vbar: Rect::default(),
            hbar: Rect::default(),
            tabs: Vec::new(),
            tab_scroll: 0.0,
            title: String::new(),
            kept: false,
        };
        for t in s.tabs {
            // One far away is not looked at now: it is read when it is shown.
            if !t.stored && t.path.as_ref().is_none_or(|p| near(p) && !p.is_file()) {
                continue;
            }
            let mut d = Doc::new(t.id);
            d.path = t.path;
            d.encoding = t.encoding.unwrap_or(d.encoding);
            d.eol = t.eol.unwrap_or(d.eol);
            (d.caret, d.anchor, d.top) = (t.caret, t.anchor, t.top);
            d.stored = t.stored;
            d.stamp = t.stamp.filter(|_| t.stored);
            d.state = State::Asleep;
            n.docs.push(d);
        }
        n.active = s.active.min(n.docs.len().saturating_sub(1));
        if n.docs.is_empty() {
            n.blank();
        }
        Ok(n)
    }

    fn doc(&mut self) -> &mut Doc {
        &mut self.docs[self.active]
    }

    fn blank(&mut self) {
        self.docs.push(Doc::new(self.next_id));
        self.next_id += 1;
        self.active = self.docs.len() - 1;
    }

    fn by_id(&mut self, id: u64) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|d| d.id == id)
    }

    fn say(&mut self, cx: &Cx<'_>, text: impl Into<String>, bad: bool) {
        self.note = Some((text.into(), bad));
        cx.timer(T_NOTE, if bad { 9000 } else { 3500 });
    }

    // --- Files ---

    fn open(&mut self, cx: &mut Cx<'_>, path: &Path) {
        let mut path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let near = near(&path);
        // "notepad shopping" is the shopping.txt there is.
        if near && path.extension().is_none() && path.try_exists().is_ok_and(|there| !there) {
            let txt = path.with_extension("txt");
            if txt.is_file() {
                path = txt;
            }
        }
        let same = |d: &Doc| {
            d.path
                .as_ref()
                .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(&path))
        };
        if let Some(i) = self.docs.iter().position(same) {
            return self.activate(cx, i);
        }
        if !self.docs[self.active].untouched() {
            self.blank();
        }
        let d = self.doc();
        d.path = Some(path.clone());
        // One that can't be looked at is no new one. Far away, reading it says (a new one if
        // it is not there).
        if !near || path.try_exists().unwrap_or(true) {
            d.state = State::Asleep;
        }
        let id = d.id;
        self.opened.push(id);
        self.remember(path);
        self.activate(cx, self.active);
    }

    fn remember(&mut self, path: PathBuf) {
        self.recent
            .retain(|p| !p.as_os_str().eq_ignore_ascii_case(&path));
        self.recent.insert(0, path);
        self.recent.truncate(15);
    }

    /// Shows a tab, reading its file if that was not done yet.
    fn activate(&mut self, cx: &mut Cx<'_>, i: usize) {
        self.active = i.min(self.docs.len() - 1);
        self.focus = Focus::Text;
        self.find.found = None;
        // What is found yet is in the other one.
        self.search.fetch_add(1, Ordering::Relaxed);
        self.wake(cx);
        self.look_outside(cx);
        self.retitle(cx);
        self.keep_soon(cx);
        if self.find.open {
            self.seek(cx, Go::Count);
        }
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        let (tx, dir) = (self.done.0.clone(), self.dir.clone());
        let d = self.doc();
        if d.state != State::Asleep {
            return;
        }
        d.state = State::Loading;
        let (id, stored, own) = (d.id, d.stored, d.path.clone());
        let path = match (stored, dir) {
            (true, Some(dir)) => session::tab_file(&dir, id),
            _ => d.path.clone().unwrap_or_default(),
        };
        cx.work(&tx, move || {
            let r = match stored {
                true => file::load_kept(&path),
                false => file::load(&path),
            };
            let r = r.map_err(|e| (not_there(&e), e.to_string()));
            // Whether another program wrote its own file meanwhile.
            let outside = own.filter(|_| stored).and_then(|p| file::stamp(&p));
            Some(Done::Loaded(id, r, stored, outside))
        });
        if cx.win.is_none() {
            self.ready(cx);
        }
    }

    /// Whether another program wrote the file shown; one that may keep whoever looks waiting
    /// (on a network share, a drive that sleeps) is looked at on a thread.
    fn look_outside(&mut self, cx: &Cx<'_>) {
        let d = &mut self.docs[self.active];
        let Some(p) = d.path.clone().filter(|_| d.state == State::Ready) else {
            return;
        };
        if near(&p) {
            return d.check_outside();
        }
        let id = d.id;
        cx.work(&self.done.0, move || {
            let now = file::stamp(&p);
            Some(Done::Stamp(id, p, now))
        });
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        let d = self.doc();
        if d.path.is_some() {
            d.stored = false;
            d.state = State::Asleep;
            d.changed_outside = false;
            self.wake(cx);
        }
    }

    fn ask_open(&self, cx: &Cx<'_>) {
        let owner = cx.win.map(|w| w.hwnd());
        let folder = self.docs[self.active]
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        cx.work(&self.done.0, move || {
            let kinds = [
                ("All files", "*.*"),
                ("Text", "*.txt;*.md;*.log;*.csv;*.ini"),
            ];
            let files = crow_win32::pick::open(owner, &kinds, folder.as_deref(), true);
            (!files.is_empty()).then_some(Done::Open(files))
        });
    }

    fn save(&mut self, cx: &mut Cx<'_>, id: u64, close: bool) {
        let busy = self.saving.contains(&id);
        let Some(d) = self.by_id(id) else {
            return;
        };
        if d.state != State::Ready {
            return;
        }
        // Another program's changes are not written over before that was said: that is looked
        // at where the file is written (a share that is gone keeps whoever looks waiting).
        let read = d.stamp.filter(|_| !busy && !d.changed_outside);
        match d.path.clone() {
            Some(p) => {
                if close {
                    self.closing = Some(id);
                }
                self.save_to(cx, id, p, read);
            }
            None => self.ask_where(cx, id, close),
        }
    }

    fn ask_where(&self, cx: &Cx<'_>, id: u64, close: bool) {
        let Some(d) = self.docs.iter().find(|d| d.id == id) else {
            return;
        };
        let owner = cx.win.map(|w| w.hwnd());
        let folder = match &d.path {
            Some(p) => p.parent().map(Path::to_path_buf),
            None => crow_win32::files::known_folder(crow_win32::files::Known::Documents)
                .map(PathBuf::from),
        };
        let name: String = match &d.path {
            Some(p) => p.file_name().unwrap_or_default().to_string_lossy().into(),
            None => {
                let bad = |c: char| c.is_control() || "<>:\"/\\|?*…".contains(c);
                let n: String = d.name().chars().filter(|&c| !bad(c)).collect();
                format!("{}.txt", n.trim())
            }
        };
        cx.work(&self.done.0, move || {
            let kinds = [("Text", "*.txt"), ("All files", "*.*")];
            let p = crow_win32::pick::save(owner, &kinds, folder.as_deref(), &name, "txt");
            Some(Done::SaveTo(id, p, close))
        });
    }

    /// Writes a tab into `path`, unless that file was written since `read`.
    fn save_to(&mut self, cx: &mut Cx<'_>, id: u64, path: PathBuf, read: Option<SystemTime>) {
        // Two would write into the same file at once.
        if self.saving.contains(&id) {
            self.again.retain(|a| a.0 != id);
            self.again.push((id, path));
            return;
        }
        // What is kept of it stays until the file is written.
        let _ = self.keep(cx, false);
        let Some(d) = self.docs.iter().find(|d| d.id == id) else {
            return;
        };
        let (text, e, l, version) = (d.text.clone(), d.encoding, d.eol, d.version());
        self.saving.push(id);
        cx.work(&self.done.0, move || {
            let r = file::save(&path, &text, e, l, read);
            Some(Done::Saved(id, path, version, r))
        });
    }

    fn close_tab(&mut self, cx: &mut Cx<'_>, id: u64) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        if self.docs[i].dirty() {
            self.activate(cx, i);
            self.ask = Some(id);
            return;
        }
        self.drop_tab(cx, id);
    }

    fn drop_tab(&mut self, cx: &mut Cx<'_>, id: u64) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        self.closed.extend(self.docs.remove(i).path);
        self.ask = None;
        if self.docs.is_empty() {
            self.blank();
            let _ = self.keep(cx, true);
            return cx.close();
        }
        let next = if self.active > i || self.active == self.docs.len() {
            self.active - 1
        } else {
            self.active
        };
        self.activate(cx, next);
    }

    // --- What is kept ---

    fn keep_soon(&self, cx: &Cx<'_>) {
        cx.timer(T_STORE, STORE_MS);
    }

    /// Keeps the tabs and what is not saved in them; `now` waits until it is written, and says
    /// why it could not be.
    fn keep(&mut self, cx: &Cx<'_>, now: bool) -> Result<(), String> {
        cx.stop(T_STORE);
        let Some(dir) = self.dir.clone() else {
            return Ok(());
        };
        let mut texts = Vec::new();
        let mut tabs = Vec::new();
        for d in &mut self.docs {
            if d.state == State::Ready {
                let dirty = d.dirty();
                // All of it when Notepad closes: what a worker is at may not get done.
                if dirty && (now || !d.stored || d.kept != d.edits) {
                    texts.push((d.id, d.text.clone()));
                    d.kept = d.edits;
                }
                d.stored = dirty;
            }
            if d.path.is_none() && !d.stored {
                continue;
            }
            tabs.push(session::Tab {
                id: d.id,
                path: d.path.clone(),
                encoding: Some(d.encoding),
                eol: Some(d.eol),
                caret: d.caret,
                anchor: d.anchor,
                top: d.top,
                stored: d.stored,
                stamp: d.stamp,
            });
        }
        let active = tabs
            .iter()
            .position(|t| t.id == self.docs[self.active].id)
            .unwrap_or(0);
        self.seq += 1;
        let job = session::Job {
            seq: self.seq,
            session: session::Session {
                wrap: self.view.wrap,
                numbers: self.view.numbers,
                size: self.view.size,
                font: self.view.font().map(String::from),
                spell: self.speller.as_ref().map(|s| s.language.clone()),
                active,
                recent: self.recent.clone(),
                tabs,
            },
            texts,
        };
        if now {
            return job.run(&dir).map_err(|e| e.to_string());
        }
        cx.work(&self.done.0, move || {
            let failed = job.run(&dir).err()?;
            Some(Done::NotKept(failed.to_string()))
        });
        Ok(())
    }

    /// The window is going away: what is being written to files is written to its end.
    fn finish(&mut self, cx: &Cx<'_>) {
        if self.saving.is_empty() {
            return;
        }
        while !self.saving.is_empty() {
            let Ok(done) = self.done.1.recv_timeout(Duration::from_secs(30)) else {
                break;
            };
            if let Done::Saved(id, path, version, r) = done {
                self.saving.retain(|s| *s != id);
                if let (Ok(stamp), Some(d)) = (r, self.by_id(id)) {
                    d.path = Some(path);
                    d.saved_as(version, stamp);
                }
            }
        }
        let _ = self.keep(cx, true);
    }

    fn retitle(&mut self, cx: &Cx<'_>) {
        let d = &self.docs[self.active];
        let mark = if d.dirty() { "• " } else { "" };
        let t = format!("{mark}{} - Notepad", d.name());
        if t != self.title {
            cx.title(&t);
            self.title = t;
        }
    }

    /// What workers are done with.
    fn ready(&mut self, cx: &mut Cx<'_>) {
        while let Some(a) = self.speller.as_mut().and_then(Speller::answer) {
            match a {
                Answer::Instead(word, v) => self.wrong_menu(cx, &word, v),
                Answer::Failed(e) => {
                    self.speller = None;
                    self.say(cx, format!("Spelling can't be checked: {e}"), true);
                }
                Answer::Ready(..) | Answer::Wrong(..) | Answer::Learned => {}
            }
        }
        while let Ok(done) = self.done.1.try_recv() {
            match done {
                Done::Loaded(id, r, stored, outside) => {
                    let active = self.docs[self.active].id == id;
                    let fresh = self.opened.contains(&id);
                    self.opened.retain(|o| *o != id);
                    let Some(d) = self.by_id(id) else { continue };
                    match r {
                        Ok(l) => {
                            let known = d.stamp.filter(|_| stored);
                            d.loaded(l, stored);
                            if fresh {
                                log_entry(d);
                            }
                            if stored {
                                d.stamp = known.or(outside);
                                d.outside(outside);
                            }
                        }
                        // It was read before: what there is stays.
                        Err((_, e)) if d.edits > 0 => {
                            d.state = State::Ready;
                            self.say(cx, format!("This file can't be read again: {e}"), true);
                        }
                        // Opened by its name and not there (far away, that is known only
                        // now): a new one.
                        Err((true, _)) if fresh && !stored => d.state = State::Ready,
                        Err((_, e)) => d.state = State::Failed(e),
                    }
                    if active {
                        self.retitle(cx);
                        if self.find.open {
                            self.seek(cx, Go::Count);
                        }
                    }
                }
                Done::Stamp(id, p, now) => {
                    if let Some(d) = self.by_id(id)
                        && d.path.as_ref() == Some(&p)
                    {
                        d.outside(now);
                    }
                }
                Done::Open(files) => {
                    for f in files {
                        self.open(cx, &f);
                    }
                }
                Done::SaveTo(id, Some(path), close) => {
                    if close {
                        self.closing = Some(id);
                    }
                    self.save_to(cx, id, path, None);
                }
                Done::SaveTo(_, None, _) => {}
                Done::Saved(id, path, version, r) => self.saved(cx, id, path, version, r),
                Done::Found(gen_, edits, found, go) => self.found(cx, gen_, edits, found, go),
                Done::NotKept(e) => {
                    for d in &mut self.docs {
                        d.kept = u64::MAX;
                    }
                    self.say(cx, format!("Unsaved changes could not be kept: {e}"), true);
                }
            }
        }
    }

    fn saved(
        &mut self,
        cx: &mut Cx<'_>,
        id: u64,
        path: PathBuf,
        version: u64,
        r: Result<Option<SystemTime>, Failed>,
    ) {
        self.saving.retain(|s| *s != id);
        let again = self.again.iter().position(|a| a.0 == id);
        let again = again.map(|i| self.again.remove(i).1);
        let close = again.is_none() && self.closing.take_if(|c| *c == id).is_some();
        let Some(d) = self.by_id(id) else { return };
        match r {
            Ok(stamp) => {
                d.path = Some(path.clone());
                d.saved_as(version, stamp);
                let dirty = d.dirty();
                self.remember(path);
                self.say(cx, "Saved", false);
                self.keep_soon(cx);
                if let Some(p) = again {
                    self.save_to(cx, id, p, None);
                } else if close && !dirty {
                    return self.drop_tab(cx, id);
                }
            }
            Err(Failed::Lossy) => self.say(
                cx,
                "Not saved: ANSI does not have all of these characters. Choose UTF-8 below.",
                true,
            ),
            Err(Failed::Changed(now)) => {
                d.stamp = Some(now);
                d.changed_outside = true;
                let text =
                    "Not saved: another program changed this file. Save again to keep yours.";
                self.say(cx, text, true);
            }
            Err(Failed::Io(e)) => {
                let denied = e.kind() == std::io::ErrorKind::PermissionDenied;
                let text = if denied && !crow_win32::elevation::elevated() {
                    "Not saved: Windows does not allow it. It may be read-only, or need \
                     administrator rights."
                        .to_string()
                } else {
                    format!("Not saved: {e}")
                };
                self.say(cx, text, true);
            }
        }
        self.retitle(cx);
    }

    // --- Editing ---

    /// After the text or the caret changed.
    fn moved(&mut self, cx: &mut Cx<'_>, edited: bool) {
        let Self {
            view, docs, active, ..
        } = self;
        view.reveal(cx.r, &mut docs[*active]);
        self.wake_caret(cx);
        self.typing = edited;
        if edited {
            self.find.found = None;
            if self.find.open {
                self.seek(cx, Go::Count);
            }
            self.retitle(cx);
        }
        self.keep_soon(cx);
    }

    fn wake_caret(&mut self, cx: &Cx<'_>) {
        self.caret_on = true;
        self.blink = 0;
        if self.focused && self.focus == Focus::Text {
            cx.timer(T_BLINK, BLINK_MS);
        }
    }

    fn can_edit(&self) -> bool {
        self.docs[self.active].state == State::Ready && self.ask.is_none()
    }

    fn type_text(&mut self, cx: &mut Cx<'_>, s: &str, how: How) {
        if self.can_edit() {
            let d = self.doc();
            let r = d.selection();
            d.edit(r, s, how);
            self.moved(cx, true);
        }
    }

    fn delete(&mut self, cx: &mut Cx<'_>, forward: bool, word: bool) {
        if !self.can_edit() {
            return;
        }
        let Self {
            view, docs, active, ..
        } = self;
        let d = &mut docs[*active];
        let mut r = d.selection();
        if r.is_empty() {
            let at = d.caret;
            let to = match (forward, word) {
                (false, false) => view.left(cx.r, d, at),
                (true, false) => view.right(cx.r, d, at),
                (f, true) => d.word_step(at, f),
            };
            r = at.min(to)..at.max(to);
        }
        let how = if forward { How::Delete } else { How::Backspace };
        d.edit(r, "", how);
        self.moved(cx, true);
    }

    fn copy(&mut self, cx: &mut Cx<'_>, cut: bool) {
        let d = self.doc();
        let r = d.selection();
        if r.is_empty() {
            return;
        }
        let s = d.text.slice(r).replace("\r\n", "\n").replace('\n', "\r\n");
        if !cx.copy(&s) {
            return self.say(cx, "The clipboard is in use by another program", true);
        }
        if cut {
            self.type_text(cx, "", How::Other);
        }
    }

    fn paste(&mut self, cx: &mut Cx<'_>) {
        let Some(s) = cx.win.and_then(crow_win32::clipboard::get_text) else {
            return;
        };
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        let s = match self.doc().eol {
            Eol::Crlf => s.replace('\n', "\r\n"),
            Eol::Lf | Eol::Cr => s,
        };
        self.type_text(cx, &s, How::Other);
    }

    fn go_to_line(&mut self, cx: &mut Cx<'_>, line: usize) {
        let d = self.doc();
        let line = line.saturating_sub(1).min(d.text.lines() - 1);
        let at = d.text.line_start(line);
        d.select(at..at);
        self.moved(cx, false);
    }

    fn zoom(&mut self, cx: &Cx<'_>, to: f32) {
        self.view.set_size(cx.r, to);
        self.keep_soon(cx);
    }

    /// A caret key in the text.
    fn caret_key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let (ctrl, shift, alt) = (cx.mods.ctrl, cx.mods.shift, cx.mods.alt);
        if alt {
            return false;
        }
        let Self {
            view, docs, active, ..
        } = self;
        let d = &mut docs[*active];
        if d.state != State::Ready {
            return false;
        }
        let at = d.caret;
        let sel = d.selection();
        let vertical = |v| v == VK_UP.0 || v == VK_DOWN.0 || v == VK_PRIOR.0 || v == VK_NEXT.0;
        if ctrl && (vk == VK_UP.0 || vk == VK_DOWN.0) {
            let row = view.row();
            let by = if vk == VK_UP.0 { -row } else { row };
            view.scroll(cx.r, d, by);
            return true;
        }
        let goal = d.goal;
        let to = match vk {
            k if k == VK_LEFT.0 && !sel.is_empty() && !shift && !ctrl => sel.start,
            k if k == VK_RIGHT.0 && !sel.is_empty() && !shift && !ctrl => sel.end,
            k if k == VK_LEFT.0 && ctrl => d.word_step(at, false),
            k if k == VK_RIGHT.0 && ctrl => d.word_step(at, true),
            k if k == VK_LEFT.0 => view.left(cx.r, d, at),
            k if k == VK_RIGHT.0 => view.right(cx.r, d, at),
            k if k == VK_UP.0 => view.down(cx.r, d, at, -1),
            k if k == VK_DOWN.0 => view.down(cx.r, d, at, 1),
            k if k == VK_PRIOR.0 || k == VK_NEXT.0 => {
                let page = view.page() * if k == VK_PRIOR.0 { -1 } else { 1 };
                let to = view.down(cx.r, d, at, page);
                view.scroll(cx.r, d, page as f32 * view.row());
                to
            }
            k if k == VK_HOME.0 && ctrl => 0,
            k if k == VK_END.0 && ctrl => d.text.len(),
            k if k == VK_HOME.0 => {
                // The first thing on the row; a second time, its very start.
                let (start, end) = view.row_ends(cx.r, d, at);
                let s = d.text.slice(start..end);
                let blank: usize = s
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .map(char::len_utf8)
                    .sum();
                let first = start + if blank < s.len() { blank } else { 0 };
                if at == first { start } else { first }
            }
            k if k == VK_END.0 => view.row_ends(cx.r, d, at).1,
            _ => return false,
        };
        let goal = if vertical(vk) { goal.or(d.goal) } else { None };
        d.caret = to;
        if !shift {
            d.anchor = to;
        }
        d.goal = goal;
        self.moved(cx, false);
        true
    }

    /// What Ctrl, Alt and function keys do, wherever the keyboard is.
    fn command_key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let (ctrl, shift, alt) = (cx.mods.ctrl, cx.mods.shift, cx.mods.alt);
        let n = self.docs.len();
        // The menus, by the letters they always had.
        let menu = match vk as u8 as char {
            'F' => Some(0),
            'E' => Some(1),
            'V' => Some(2),
            _ => None,
        };
        if let Some(i) = menu.filter(|_| alt && !ctrl && !shift) {
            return self.open_menu(cx, (MENU, i));
        }
        let c = match (vk as u8 as char, ctrl, shift, alt) {
            ('N' | 'T', true, false, false) | ('N', true, true, false) => M_NEW,
            ('T', true, true, false) => M_REOPEN,
            ('O', true, false, false) => M_OPEN,
            ('S', true, false, false) => M_SAVE,
            ('S', true, true, false) => M_SAVE_AS,
            ('W', true, _, false) => M_CLOSE,
            ('P', true, false, false) => M_PRINT,
            ('F', true, false, false) => M_FIND,
            ('H', true, false, false) => M_REPLACE,
            ('G', true, false, false) => M_GOTO,
            ('Z', false, false, true) => M_WRAP,
            _ => match vk {
                0x72 => {
                    // F3
                    let back = shift;
                    if self.find.field.text.is_empty() {
                        self.command(cx, M_FIND);
                    } else {
                        self.seek(cx, if back { Go::Back } else { Go::Next });
                    }
                    return true;
                }
                0x73 if ctrl => M_CLOSE, // Ctrl+F4
                k if k == VK_F5.0 && !ctrl => M_DATE,
                0xBB | 0x6B if ctrl => M_BIGGER,
                0xBD | 0x6D if ctrl => M_SMALLER,
                0x30 | 0x60 if ctrl => M_NORMAL,
                k if k == VK_TAB.0 && ctrl => {
                    let step = if shift { n - 1 } else { 1 };
                    self.activate(cx, (self.active + step) % n);
                    return true;
                }
                0x31..=0x39 if ctrl => {
                    // Ctrl+1 to 8, and 9 for the last.
                    let i = if vk == 0x39 {
                        n - 1
                    } else {
                        (vk - 0x31) as usize
                    };
                    if i < n {
                        self.activate(cx, i);
                    }
                    return true;
                }
                _ => return false,
            },
        };
        self.command(cx, c);
        true
    }

    fn command(&mut self, cx: &mut Cx<'_>, c: usize) {
        let id = self.docs[self.active].id;
        match c {
            M_NEW => {
                self.blank();
                self.activate(cx, self.active);
            }
            M_OPEN => self.ask_open(cx),
            M_REOPEN => {
                if let Some(p) = self.closed.pop() {
                    self.open(cx, &p);
                }
            }
            M_SAVE => self.save(cx, id, false),
            M_SAVE_AS => {
                if self.docs[self.active].state == State::Ready {
                    self.ask_where(cx, id, false);
                }
            }
            M_SAVE_ALL => {
                let all: Vec<u64> = self
                    .docs
                    .iter()
                    .filter(|d| d.dirty() && d.path.is_some())
                    .map(|d| d.id)
                    .collect();
                for id in all {
                    self.save(cx, id, false);
                }
            }
            M_PRINT => {
                let d = &self.docs[self.active];
                if d.state == State::Ready {
                    // More than that is not printed.
                    let end = d.text.floor(d.text.len().min(8 << 20));
                    let r = crow_ui::print::text(&d.name(), &d.text.slice(0..end));
                    if let Err(e) = r {
                        eprintln!("print: {e}");
                    }
                }
            }
            M_SHOW => {
                if let Some(p) = &self.docs[self.active].path
                    && let Err(e) = crow_win32::filesapp::show(p)
                {
                    self.say(cx, format!("Can't open Files: {e}"), true);
                }
            }
            M_CLOSE => self.close_tab(cx, id),
            M_EXIT => cx.close(),
            M_UNDO | M_REDO => {
                if self.can_edit() {
                    let d = self.doc();
                    let did = if c == M_UNDO { d.undo() } else { d.redo() };
                    if did {
                        self.moved(cx, true);
                    }
                }
            }
            M_CUT => self.copy(cx, true),
            M_COPY => self.copy(cx, false),
            M_PASTE => self.paste(cx),
            M_DELETE => self.delete(cx, true, false),
            M_ALL => {
                let d = self.doc();
                (d.anchor, d.caret) = (0, d.text.len());
                d.goal = None;
                self.wake_caret(cx);
            }
            M_DATE => {
                self.type_text(cx, &now(), How::Other);
            }
            M_FIND | M_REPLACE => {
                let d = self.doc();
                let r = d.selection();
                if !r.is_empty() && r.len() < 200 {
                    let s = d.text.slice(r);
                    if !s.contains('\n') {
                        self.find.field.set(&s);
                        self.find.regex = false;
                    }
                }
                self.find.field.select_all();
                self.find.open = true;
                self.find.replace = c == M_REPLACE;
                self.line = None;
                self.focus = Focus::Find;
                self.seek(cx, Go::Count);
            }
            M_GOTO => {
                let d = self.doc();
                let line = d.text.line_of(d.caret) + 1;
                self.line = Some(Field::with(&line.to_string()));
                self.find.open = false;
                self.focus = Focus::Line;
            }
            M_WRAP => {
                self.view.wrap = !self.view.wrap;
                self.view.forget();
                self.moved(cx, false);
            }
            M_NUMBERS => {
                self.view.numbers = !self.view.numbers;
                self.keep_soon(cx);
            }
            M_SPELL => {
                self.speller = match self.speller.take() {
                    Some(_) => None,
                    None => Some(Speller::start("", cx.win)),
                };
                self.keep_soon(cx);
            }
            M_ADD | M_IGNORE => {
                let Some((r, ..)) = self.wrong.take() else {
                    return;
                };
                let word = self.doc().text.slice(r);
                if let Some(s) = &self.speller {
                    if c == M_ADD {
                        s.add(&word);
                    } else {
                        s.ignore(&word);
                    }
                }
            }
            c if (M_LANGUAGE..M_LANGUAGE + 20).contains(&c) => {
                let all = self.speller.as_ref().map(|s| &s.languages);
                if let Some((l, _)) = all.and_then(|l| l.get(c - M_LANGUAGE)) {
                    self.speller = Some(Speller::start(l, cx.win));
                    self.keep_soon(cx);
                }
            }
            c if (M_INSTEAD..M_INSTEAD + 10).contains(&c) => {
                let Some((r, _, v)) = self.wrong.take() else {
                    return;
                };
                if let Some(w) = v.get(c - M_INSTEAD)
                    && self.can_edit()
                    && r.end <= self.doc().text.len()
                {
                    self.doc().edit(r, w, How::Other);
                    self.moved(cx, true);
                    self.typing = false;
                }
            }
            M_BIGGER => self.zoom(cx, self.view.size + 1.0),
            M_SMALLER => self.zoom(cx, self.view.size - 1.0),
            M_NORMAL => self.zoom(cx, view::DEFAULT_SIZE),
            c if (M_FONT..M_FONT + FONTS.len()).contains(&c) => {
                self.view.set_font(cx.r, FONTS[c - M_FONT]);
                self.keep_soon(cx);
            }
            c if (M_RECENT..M_RECENT + 50).contains(&c) => {
                if let Some(p) = self.recent.get(c - M_RECENT).cloned() {
                    if !near(&p) || p.is_file() {
                        self.open(cx, &p);
                    } else {
                        self.recent.remove(c - M_RECENT);
                        self.say(cx, format!("{} is not there any more", p.display()), true);
                    }
                }
            }
            c if (M_ENCODING..M_ENCODING + 10).contains(&c) => {
                let Some(e) = Encoding::ALL.get(c - M_ENCODING) else {
                    return;
                };
                let d = self.doc();
                if d.encoding != *e {
                    d.encoding = *e;
                    d.touch();
                }
                self.moved(cx, true);
            }
            c if (M_EOL..M_EOL + 10).contains(&c) => {
                let Some(e) = Eol::ALL.get(c - M_EOL) else {
                    return;
                };
                if self.can_edit() {
                    let d = self.doc();
                    if d.eol != *e {
                        let t = file::with_eol(&d.text, *e);
                        d.eol = *e;
                        d.replace_all(t);
                    }
                    self.moved(cx, true);
                }
            }
            _ => {}
        }
    }

    // --- Find ---

    /// Searches on a worker; what it finds comes back as [`Done::Found`].
    fn seek(&mut self, cx: &mut Cx<'_>, go: Go) {
        let f = &mut self.find;
        let q = Query {
            text: f.field.text.clone(),
            case: f.case,
            word: f.word,
            regex: f.regex,
        };
        f.wrong = None;
        let mine = self.search.fetch_add(1, Ordering::Relaxed) + 1;
        if q.text.is_empty() {
            (f.finder, f.found) = (None, None);
            return;
        }
        match (Finder::new(&q), Finder::new(&q)) {
            (Ok(a), Ok(b)) => {
                f.finder = Some(a);
                let d = &self.docs[self.active];
                let (text, edits, sel) = (d.text.clone(), d.edits, d.selection());
                let (from, back) = match go {
                    Go::Type | Go::Count => (sel.start, false),
                    Go::Next => (sel.end, false),
                    Go::Back => (sel.start, true),
                };
                let stop = self.search.clone();
                cx.work(&self.done.0, move || {
                    let found = find::search(&b, &text, from, back, &stop, mine);
                    Some(Done::Found(mine, edits, found, go))
                });
                if cx.win.is_none() {
                    self.ready(cx);
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                f.wrong = Some(e);
                (f.finder, f.found) = (None, None);
            }
        }
    }

    fn found(&mut self, cx: &mut Cx<'_>, mine: u64, edits: u64, found: Found, go: Go) {
        if mine != self.search.load(Ordering::Relaxed) || edits != self.docs[self.active].edits {
            return;
        }
        if go != Go::Count
            && let Some((r, _)) = &found.at
        {
            self.doc().select(r.clone());
            self.moved(cx, false);
        }
        self.find.found = Some(found);
    }

    /// Replaces the match that is selected, and goes to the next.
    fn replace(&mut self, cx: &mut Cx<'_>) {
        if !self.can_edit() {
            return;
        }
        let Some(f) = &self.find.finder else { return };
        let d = &self.docs[self.active];
        let r = d.selection();
        let line = d.text.line_of(r.start);
        let ls = d.text.line_start(line);
        let s = d.text.slice(ls..d.text.line_end(line));
        if !r.is_empty() && f.first(&s, r.start - ls) == Some(r.start - ls..r.end - ls) {
            let with = f.replacement(&s, r.start - ls..r.end - ls, &self.find.with.text);
            self.doc().edit(r, &with, How::Other);
            self.moved(cx, true);
        }
        self.seek(cx, Go::Next);
    }

    fn replace_all(&mut self, cx: &mut Cx<'_>) {
        if !self.can_edit() {
            return;
        }
        let Some(f) = &self.find.finder else { return };
        let (t, n) = find::replace_all(f, &self.docs[self.active].text, &self.find.with.text);
        if n > 0 {
            self.doc().replace_all(t);
            self.moved(cx, true);
        }
        self.say(
            cx,
            format!("Replaced {}", plural(n, "match", "matches")),
            false,
        );
    }

    fn close_find(&mut self) {
        self.find.open = false;
        self.line = None;
        self.focus = Focus::Text;
    }

    fn field(&mut self) -> Option<&mut Field> {
        match self.focus {
            Focus::Text => None,
            Focus::Find => Some(&mut self.find.field),
            Focus::With => Some(&mut self.find.with),
            Focus::Line => self.line.as_mut(),
        }
    }

    // --- Mouse ---

    fn place(&mut self, cx: &Cx<'_>, x: f32, y: f32) -> usize {
        let Self {
            view, docs, active, ..
        } = self;
        view.at(cx.r, &mut docs[*active], x, y)
    }

    fn grain(&self, at: usize, g: Grain) -> Range<usize> {
        let d = &self.docs[self.active];
        match g {
            Grain::Char => at..at,
            Grain::Word => d.word(at),
            Grain::Line => d.whole_line(at),
        }
    }

    fn press(&mut self, cx: &mut Cx<'_>, x: f32, y: f32, clicks: u32) {
        self.focus = Focus::Text;
        self.typing = false;
        self.wake_caret(cx);
        let at = self.place(cx, x, y);
        let g = match clicks {
            1 => Grain::Char,
            2 => Grain::Word,
            _ => Grain::Line,
        };
        let r = if cx.mods.shift && clicks == 1 {
            let a = self.doc().anchor;
            a..a
        } else {
            self.grain(at, g)
        };
        self.origin = r;
        self.drag = Drag::Select(g);
        self.select_to(cx, x, y);
    }

    /// Selects from where the drag began to a point.
    fn select_to(&mut self, cx: &Cx<'_>, x: f32, y: f32) {
        let Drag::Select(g) = self.drag else { return };
        let at = self.place(cx, x, y);
        let r = self.grain(at, g);
        let o = self.origin.clone();
        let d = self.doc();
        if at < o.start {
            (d.anchor, d.caret) = (o.end, r.start);
        } else {
            (d.anchor, d.caret) = (o.start, r.end.max(o.end));
            if g == Grain::Char {
                d.caret = at;
            }
        }
        d.goal = None;
    }

    fn scroll_bar(&mut self, cx: &Cx<'_>, y: f32) {
        let Drag::Scroll(grip) = self.drag else {
            return;
        };
        let area = self.frame(cx.size);
        let room = area.h - self.vbar.h;
        if room > 0.0 {
            let part = (y - grip - area.y) / room;
            let Self {
                view, docs, active, ..
            } = self;
            view.scroll_to(cx.r, &mut docs[*active], part);
        }
    }

    /// Where the text goes.
    fn frame(&self, size: (f32, f32)) -> Rect {
        let top = TITLE_H + BAR_H;
        Rect::new(0.0, top, size.0, (size.1 - top - STATUS_H).max(40.0))
    }

    fn wheel(&mut self, cx: &mut Cx<'_>, y: f32, notches: f32, across: bool) {
        if y < TITLE_H {
            self.tab_scroll = (self.tab_scroll - notches * 60.0).max(0.0);
            return;
        }
        if cx.mods.ctrl {
            let to = self.view.size + notches.signum();
            return self.zoom(cx, to);
        }
        let Self {
            view, docs, active, ..
        } = self;
        let d = &mut docs[*active];
        if across || cx.mods.shift {
            if !view.wrap {
                let room = (view.widest + 40.0 - view.area.w).max(0.0);
                d.dx = (d.dx - notches * 60.0).clamp(0.0, room);
            }
        } else {
            let row = view.row();
            let by = crow_win32::wheel::by(notches, 3.0 * row, view.area.h - row);
            view.scroll(cx.r, d, -by);
        }
    }

    // --- Drawing ---

    fn draw_tabs(&mut self, ui: &mut Ui<'_, '_>) {
        let w = ui.size().0 - crow_ui::caption::WIDTH - 24.0;
        let st = ui.st;
        let widths: Vec<f32> = self
            .docs
            .iter()
            .map(|d| (ui.width(&d.name(), &st.body) + 60.0).clamp(96.0, 220.0))
            .collect();
        let total: f32 = widths.iter().sum::<f32>() + 4.0 * widths.len() as f32;
        let room = w - 46.0;
        // All of them if they fit; else as narrow as they can be, and then they scroll.
        let squeeze = (room / total).clamp(0.0, 1.0);
        let min = 72.0;
        let widths: Vec<f32> = widths.iter().map(|x| (x * squeeze).max(min)).collect();
        let total: f32 = widths.iter().sum::<f32>() + 4.0 * widths.len() as f32;
        let before: f32 = widths[..self.active].iter().sum::<f32>() + 4.0 * self.active as f32;
        let most = (total - room).max(0.0);
        self.tab_scroll = self.tab_scroll.clamp(0.0, most);
        if !matches!(self.drag, Drag::Tab(_)) {
            let (a, b) = (before, before + widths[self.active]);
            self.tab_scroll = self.tab_scroll.max(b - room).min(a).max(0.0);
        }
        let scroll = self.tab_scroll;
        self.tabs.clear();
        ui.clip(Rect::new(8.0, 0.0, room, TITLE_H), |ui| {
            let mut x = 8.0 - scroll;
            for (i, d) in self.docs.iter().enumerate() {
                let r = Rect::new(x, 6.0, widths[i], TITLE_H - 8.0);
                self.tabs.push(r);
                let on = i == self.active;
                let hot = ui.hot((TAB, i)) || ui.hot((TAB_X, i));
                if on {
                    ui.c.fill_round_rect(r, 8.0, CARD_HOVER);
                } else if hot {
                    ui.c.fill_round_rect(r, 8.0, CARD);
                }
                ui.hit(r, (TAB, i));
                let color = if on { TEXT } else { MUTED };
                let t = Rect::new(r.x + 12.0, r.y, r.w - 42.0, r.h);
                ui.text(&d.name(), &st.body, t, color);
                let k = Rect::new(r.right() - 28.0, r.y + (r.h - 22.0) / 2.0, 22.0, 22.0);
                if hot || (on && !d.dirty()) {
                    let c = ui.plate(k, 6.0, (TAB_X, i), Kind::Flat(false));
                    ui.glyph('\u{E711}', &st.glyph_small, k, c);
                } else if d.dirty() {
                    let (cx, cy) = (k.x + 11.0, k.y + 11.5);
                    ui.c.fill_ellipse(cx, cy, 3.5, 3.5, color);
                }
                x += widths[i] + 4.0;
            }
        });
        let x = (8.0 + total).min(8.0 + room) + 2.0;
        let plus = Rect::new(x, 9.0, 30.0, 28.0);
        let c = ui.plate(plus, 7.0, NEW, Kind::Flat(false));
        ui.glyph('\u{E710}', &st.glyph_small, plus, c);
    }

    fn draw_bar(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let w = ui.size().0;
        let y = TITLE_H + 3.0;
        let mut x = 10.0;
        for (i, label) in ["File", "Edit", "View"].iter().enumerate() {
            let bw = ui.width(label, &st.body) + 24.0;
            let r = Rect::new(x, y, bw, BAR_H - 8.0);
            let c = ui.plate(r, 7.0, (MENU, i), Kind::Flat(false));
            ui.text(label, &st.body_c, r, c);
            x += bw + 2.0;
        }
        let tools = [
            (M_FIND, '\u{E721}', self.find.open),
            (M_WRAP, '\u{E751}', self.view.wrap),
        ];
        let mut x = w - 10.0;
        for (id, glyph, on) in tools {
            x -= 34.0;
            let r = Rect::new(x, y, 32.0, BAR_H - 8.0);
            ui.icon(r, glyph, (TOOL, id), Kind::Flat(on));
        }
        ui.c.line(
            (0.0, TITLE_H + BAR_H - 0.5),
            (w, TITLE_H + BAR_H - 0.5),
            BORDER.with_alpha(0.06),
            1.0,
        );
    }

    fn draw_status(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let y = h - STATUS_H;
        ui.c.fill_rect(Rect::new(0.0, y, w, STATUS_H), Color::rgba(0, 0, 0, 0.16));
        let d = &self.docs[self.active];
        let mut right = w - 8.0;
        let percent = format!("{:.0}%", self.view.size / view::DEFAULT_SIZE * 100.0);
        for (i, label) in [d.encoding.name(), d.eol.name(), &percent]
            .into_iter()
            .enumerate()
        {
            let bw = ui.width(label, &st.small) + 20.0;
            let r = Rect::new(right - bw, y + 3.0, bw, STATUS_H - 6.0);
            ui.plate(r, 5.0, (STATUS, i), Kind::Flat(false));
            ui.text(label, &st.small_c, r, MUTED);
            right -= bw + 2.0;
        }
        let line = d.text.line_of(d.caret);
        let col = d.text.slice(d.text.line_start(line)..d.caret);
        let mut s = format!(
            "Line {}, column {}",
            group(line + 1),
            group(col.chars().count() + 1)
        );
        let sel = d.selection();
        if sel.len() > 4 << 20 {
            s.push_str(&format!("   {} MB selected", sel.len() >> 20));
        } else if !sel.is_empty() {
            let n = d.text.slice(sel).replace("\r\n", "\n").chars().count();
            s.push_str(&format!(
                "   {} selected",
                plural(n, "character", "characters")
            ));
        } else {
            s.push_str(&format!("   {}", plural(d.text.lines(), "line", "lines")));
        }
        let (s, color) = match &self.note {
            Some((n, bad)) => (n.clone(), if *bad { AMBER } else { TEXT }),
            None => match &d.state {
                State::Loading => ("Opening…".into(), MUTED),
                _ => (s, MUTED),
            },
        };
        let r = Rect::new(18.0, y, (right - 26.0).max(0.0), STATUS_H);
        ui.text(&s, &st.small, r, color);
    }

    /// The find bar: at the top right, over the text.
    fn draw_find(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let w = ui.size().0;
        let top = TITLE_H + BAR_H + 8.0;
        let cw = 520.0f32.min(w - 32.0);
        let ch = if self.find.replace { 84.0 } else { 46.0 };
        let card = Rect::new(w - cw - 22.0, top, cw, ch);
        ui.c.shadow(card, 10.0, 4.0, 18.0, Color::rgba(0, 0, 0, 0.45));
        ui.c.fill_round_rect(card, 10.0, Color::rgba(40, 40, 46, 0.98));
        ui.c.stroke_round_rect(card.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        ui.hit(card, (FIND_BTN, 99));
        let y = card.y + 8.0;
        let chevron = Rect::new(card.x + 8.0, y, 26.0, 30.0);
        let g = if self.find.replace {
            '\u{E70D}'
        } else {
            '\u{E76C}'
        };
        let c = ui.plate(chevron, 6.0, (FIND_BTN, 0), Kind::Flat(false));
        ui.glyph(g, &st.glyph_small, chevron, c);
        // From the right: close, next, previous, what counts, how many.
        let mut x = card.right() - 8.0;
        for (i, g) in [(1, '\u{E711}'), (2, '\u{E74B}'), (3, '\u{E74A}')] {
            x -= 30.0;
            let r = Rect::new(x, y, 30.0, 30.0);
            let c = ui.plate(r, 6.0, (FIND_BTN, i), Kind::Flat(false));
            ui.glyph(g, &st.glyph_small, r, c);
        }
        for (i, label, on) in [
            (6, ".*", self.find.regex),
            (5, "W", self.find.word),
            (4, "Aa", self.find.case),
        ] {
            x -= 30.0;
            let r = Rect::new(x, y + 2.0, 28.0, 26.0);
            let c = ui.plate(r, 6.0, (FIND_BTN, i), Kind::Flat(on));
            let c = if on { ACCENT } else { c.with_alpha(0.7) };
            ui.text(label, &st.small_c, r, c);
        }
        let (count, color) = match (&self.find.wrong, &self.find.found) {
            (Some(_), _) => ("Not valid".into(), AMBER),
            (_, Some(f)) if f.total == 0 => ("None".into(), RED),
            (_, Some(f)) => {
                let sel = self.docs[self.active].selection();
                match &f.at {
                    Some((r, i)) if *r == sel => {
                        (format!("{} of {}", group(i + 1), group(f.total)), MUTED)
                    }
                    _ => (group(f.total), MUTED),
                }
            }
            _ => (String::new(), MUTED),
        };
        x -= 92.0;
        ui.text(&count, &st.small_c, Rect::new(x, y, 88.0, 30.0), color);
        let left = card.x + 40.0;
        let field = Rect::new(left, y, (x - left).max(60.0), 30.0);
        let on = self.focus == Focus::Find;
        self.find.field.draw(ui, field, FIND, on, "Find");
        if self.find.replace {
            let y = y + 38.0;
            let mut x = card.right() - 8.0;
            for (i, label) in [(8, "All"), (7, "Replace")] {
                let bw = ui.button_w(label);
                x -= bw;
                ui.button(
                    Rect::new(x, y, bw, 30.0),
                    label,
                    (FIND_BTN, i),
                    Kind::Normal,
                );
                x -= 6.0;
            }
            let r = Rect::new(left, y, x - left, 30.0);
            let on = self.focus == Focus::With;
            self.find.with.draw(ui, r, WITH, on, "Replace with");
        }
        if let Some(e) = self.find.wrong {
            let r = Rect::new(card.x, card.bottom() + 4.0, card.w, 24.0);
            ui.text(e, &st.small_r, r, AMBER);
        }
    }

    fn draw_goto(&mut self, ui: &mut Ui<'_, '_>) {
        let Some(f) = &mut self.line else { return };
        let st = ui.st;
        let w = ui.size().0;
        let card = Rect::new(w - 282.0, TITLE_H + BAR_H + 8.0, 260.0, 46.0);
        ui.c.shadow(card, 10.0, 4.0, 18.0, Color::rgba(0, 0, 0, 0.45));
        ui.c.fill_round_rect(card, 10.0, Color::rgba(40, 40, 46, 0.98));
        ui.c.stroke_round_rect(card.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        ui.hit(card, (FIND_BTN, 99));
        let t = Rect::new(card.x + 14.0, card.y, 80.0, card.h);
        ui.text("Go to line", &st.body, t, TEXT);
        let r = Rect::new(card.x + 92.0, card.y + 8.0, 156.0, 30.0);
        f.draw(ui, r, LINE, self.focus == Focus::Line, "");
    }

    fn draw_banner(&self, ui: &mut Ui<'_, '_>, frame: Rect) -> f32 {
        let d = &self.docs[self.active];
        if !d.changed_outside {
            return 0.0;
        }
        let st = ui.st;
        let r = Rect::new(frame.x + 10.0, frame.y + 8.0, frame.w - 20.0, 40.0);
        ui.c.fill_round_rect(r, 8.0, AMBER.with_alpha(0.16));
        let text = if d.dirty() {
            "Another program changed this file. Reloading loses what you changed."
        } else {
            "Another program changed this file."
        };
        let t = Rect::new(r.x + 14.0, r.y, r.w - 220.0, r.h);
        ui.text(text, &st.body, t, TEXT);
        let mut x = r.right() - 6.0;
        for (i, label) in [(1, "Keep mine"), (0, "Reload")] {
            let bw = ui.button_w(label);
            x -= bw;
            let b = Rect::new(x, r.y + 6.0, bw, 28.0);
            ui.button(b, label, (BANNER, i), Kind::Normal);
            x -= 6.0;
        }
        48.0
    }

    fn click(&mut self, cx: &mut Cx<'_>, id: Id) {
        let ask = self.ask;
        match id {
            NEW => self.command(cx, M_NEW),
            (TAB_X, i) => {
                if let Some(d) = self.docs.get(i) {
                    let id = d.id;
                    self.close_tab(cx, id);
                }
            }
            (TOOL, c) if c == M_FIND && self.find.open => self.close_find(),
            (TOOL, c) => self.command(cx, c),
            (FIND_BTN, b) => match b {
                0 => self.find.replace = !self.find.replace,
                1 => self.close_find(),
                2 => self.seek(cx, Go::Next),
                3 => self.seek(cx, Go::Back),
                4..=6 => {
                    let f = &mut self.find;
                    let s = [&mut f.case, &mut f.word, &mut f.regex];
                    let s = s.into_iter().nth(b - 4).expect("three of them");
                    *s = !*s;
                    self.seek(cx, Go::Type);
                }
                7 => self.replace(cx),
                8 => self.replace_all(cx),
                _ => {}
            },
            (BANNER, 0) => self.reload(cx),
            (BANNER, _) => self.doc().changed_outside = false,
            (ASK, b) => {
                let Some(id) = ask else { return };
                self.ask = None;
                match b {
                    0 => self.save(cx, id, true),
                    1 => self.drop_tab(cx, id),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// The menus under File, Edit, View and in the status bar; they open on the press.
    fn open_menu(&mut self, cx: &mut Cx<'_>, id: Id) -> bool {
        let d = &self.docs[self.active];
        let sel = !d.selection().is_empty();
        let (entries, at) = match id {
            (MENU, 0) => {
                let recent: Vec<Entry> = self
                    .recent
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let n = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                        item(M_RECENT + i, '\u{E8A5}', &n)
                    })
                    .collect();
                let mut v = vec![
                    item(M_NEW, '\u{E710}', "New tab\tCtrl+N"),
                    item(M_OPEN, '\u{E8E5}', "Open…\tCtrl+O"),
                ];
                if !recent.is_empty() {
                    v.push(Entry::Sub {
                        glyph: '\u{E823}',
                        picture: None,
                        label: "Recent".into(),
                        entries: recent,
                    });
                }
                v.extend([
                    Entry::Separator,
                    item(M_SAVE, '\u{E74E}', "Save\tCtrl+S"),
                    item(M_SAVE_AS, '\u{E792}', "Save as…\tCtrl+Shift+S"),
                    item(M_SAVE_ALL, '\u{E8C8}', "Save all"),
                    item(M_PRINT, '\u{E749}', "Print…\tCtrl+P"),
                    maybe(M_SHOW, '\u{E838}', "Show in Files", d.path.is_some()),
                    Entry::Separator,
                    maybe(
                        M_REOPEN,
                        '\u{E7A7}',
                        "Open the closed tab again\tCtrl+Shift+T",
                        !self.closed.is_empty(),
                    ),
                    item(M_CLOSE, '\u{E711}', "Close tab\tCtrl+W"),
                    item(M_EXIT, '\u{E7E8}', "Exit"),
                ]);
                (v, 10.0)
            }
            (MENU, 1) => (
                vec![
                    maybe(M_UNDO, '\u{E7A7}', "Undo\tCtrl+Z", d.can_undo()),
                    maybe(M_REDO, '\u{E7A6}', "Redo\tCtrl+Y", d.can_redo()),
                    Entry::Separator,
                    maybe(M_CUT, '\u{E8C6}', "Cut\tCtrl+X", sel),
                    maybe(M_COPY, '\u{E8C8}', "Copy\tCtrl+C", sel),
                    item(M_PASTE, '\u{E77F}', "Paste\tCtrl+V"),
                    maybe(M_DELETE, '\u{E74D}', "Delete\tDel", sel),
                    Entry::Separator,
                    item(M_FIND, '\u{E721}', "Find\tCtrl+F"),
                    item(M_REPLACE, '\u{E8AB}', "Replace\tCtrl+H"),
                    item(M_GOTO, '\u{E8AD}', "Go to line\tCtrl+G"),
                    Entry::Separator,
                    item(M_ALL, '\u{E8B3}', "Select all\tCtrl+A"),
                    item(M_DATE, '\u{E787}', "Time and date\tF5"),
                ],
                58.0,
            ),
            (MENU, _) => {
                let mut v = vec![
                    choice(M_WRAP, "Word wrap\tAlt+Z", self.view.wrap),
                    choice(M_NUMBERS, "Line numbers", self.view.numbers),
                    choice(M_SPELL, "Check spelling", self.speller.is_some()),
                ];
                if let Some(s) = self.speller.as_ref().filter(|s| s.languages.len() > 1) {
                    let all = s.languages.iter().take(20).enumerate();
                    v.push(Entry::Sub {
                        glyph: '\u{F2B7}',
                        picture: None,
                        label: "Language".into(),
                        entries: all
                            .map(|(i, (l, name))| choice(M_LANGUAGE + i, name, *l == s.language))
                            .collect(),
                    });
                }
                v.extend([
                    Entry::Separator,
                    item(M_BIGGER, '\u{E8A3}', "Larger\tCtrl+Plus"),
                    item(M_SMALLER, '\u{E71F}', "Smaller\tCtrl+Minus"),
                    item(M_NORMAL, '\u{E7A7}', "Normal size\tCtrl+0"),
                    Entry::Sub {
                        glyph: '\u{E8D2}',
                        picture: None,
                        label: "Font".into(),
                        entries: FONTS
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| cx.r.has_font(f))
                            .map(|(i, f)| choice(M_FONT + i, f, *f == self.view.family()))
                            .collect(),
                    },
                ]);
                (v, 106.0)
            }
            (STATUS, 0) => (
                Encoding::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, e)| choice(M_ENCODING + i, e.name(), *e == d.encoding))
                    .collect(),
                cx.at.0,
            ),
            (STATUS, 1) => (
                Eol::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, e)| choice(M_EOL + i, e.name(), *e == d.eol))
                    .collect(),
                cx.at.0,
            ),
            (STATUS, _) => {
                self.command(cx, M_NORMAL);
                return true;
            }
            _ => return false,
        };
        let y = if id.0 == MENU {
            TITLE_H + BAR_H - 2.0
        } else {
            cx.size.1 - STATUS_H - 2.0
        };
        cx.menu(entries, (at, y));
        true
    }
}

impl App for Notepad {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        let mut frame = self.frame((w, h));
        ui.c.fill_round_rect_on_base(frame, 0.0, Color::rgba(0, 0, 0, 0.14));
        ui.hit(frame, EDITOR);
        self.draw_tabs(ui);
        self.draw_bar(ui);
        let down = self.draw_banner(ui, frame);
        frame.y += down;
        frame.h -= down;
        let st = ui.st;
        let caret = self.focused && self.caret_on && self.focus == Focus::Text;
        let Self {
            view,
            docs,
            active,
            find,
            speller,
            typing,
            ..
        } = self;
        let d = &mut docs[*active];
        match &d.state {
            State::Failed(e) => {
                let r = Rect::new(frame.x, frame.y + frame.h * 0.35, frame.w, 30.0);
                let text = format!("This file can't be opened: {e}");
                ui.text(&text, &st.body_c, r, MUTED);
            }
            State::Ready => {
                let marks = find.finder.as_ref().filter(|_| find.open);
                let spell = speller.as_mut().map(|s| (s, *typing));
                view.draw(ui, d, frame, caret, marks, spell);
                self.vbar = ui.scrollbar(
                    Rect::new(frame.x, frame.y, frame.w - 2.0, frame.h),
                    view.position,
                    view.shown,
                    SCROLL,
                );
                self.hbar = Rect::default();
                let whole = view.widest + 40.0;
                if !view.wrap && whole > view.area.w {
                    let a = view.area;
                    let bw = (a.w * a.w / whole).max(40.0);
                    let x = a.x + (a.w - bw) * (d.dx / (whole - a.w)).clamp(0.0, 1.0);
                    let y = frame.bottom() - 10.0;
                    self.hbar = Rect::new(x, y, bw, 10.0);
                    let alpha = if ui.hot(ACROSS) { 0.38 } else { 0.24 };
                    let white = Color::rgba(255, 255, 255, alpha);
                    ui.c.fill_round_rect(Rect::new(x, y + 3.0, bw, 5.0), 2.5, white);
                    ui.hit(self.hbar, ACROSS);
                }
            }
            State::Asleep | State::Loading => {}
        }
        self.draw_status(ui);
        if self.find.open {
            self.draw_find(ui);
        }
        self.draw_goto(ui);
        if let Some(id) = self.ask
            && let Some(d) = self.docs.iter().find(|d| d.id == id)
        {
            let title = format!("Save \"{}\"?", d.name());
            ui.ask(
                &title,
                "It has changes that are not saved.",
                &[
                    ("Cancel", (ASK, 2), Kind::Normal),
                    ("Don't save", (ASK, 1), Kind::Normal),
                    ("Save", (ASK, 0), Kind::Primary),
                ],
            );
        }
    }

    fn cursor(&self, _x: f32, _y: f32, over: Option<Id>) -> Cursor {
        match over {
            _ if matches!(self.drag, Drag::Select(_)) => Cursor::Text,
            Some(EDITOR | FIND | WITH | LINE) => Cursor::Text,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {
                self.open_msg = crow_win32::msg::register(OPEN);
                for p in std::mem::take(&mut self.opening) {
                    self.open(cx, &p);
                }
                self.wake(cx);
                self.retitle(cx);
                self.wake_caret(cx);
                let spell = self.spell_at_start.take();
                self.speller = spell.map(|l| Speller::start(&l, cx.win));
            }
            Ev::Posted(m) if m.id == self.open_msg && m.id != 0 => {
                let files = self.dir.as_deref().map(session::asked).unwrap_or_default();
                for p in files {
                    self.open(cx, &p);
                }
            }
            Ev::Dropped(files) => {
                for p in files.iter().filter(|p| !near(p) || p.is_file()) {
                    self.open(cx, p);
                }
            }
            Ev::Ready => self.ready(cx),
            Ev::Picked(c) => self.command(cx, c),
            Ev::Focus(on) => {
                self.focused = on;
                if on {
                    self.look_outside(cx);
                    self.wake_caret(cx);
                } else {
                    cx.stop(T_BLINK);
                    let _ = self.keep(cx, false);
                }
            }
            Ev::Timer(T_STORE) => {
                let _ = self.keep(cx, false);
                return false;
            }
            Ev::Timer(T_BLINK) => {
                self.caret_on = !self.caret_on;
                self.blink += 1;
                if self.blink >= BLINKS {
                    self.caret_on = true;
                    cx.stop(T_BLINK);
                }
            }
            Ev::Timer(T_NOTE) => {
                cx.stop(T_NOTE);
                self.note = None;
            }
            Ev::Timer(T_DRAG) => {
                // Faster the further outside the mouse is.
                let a = self.view.area;
                let (x, y) = cx.at;
                let out = (y - a.bottom()).max(0.0) - (a.y - y).max(0.0);
                if out == 0.0 || !matches!(self.drag, Drag::Select(_)) {
                    cx.stop(T_DRAG);
                } else {
                    let Self {
                        view, docs, active, ..
                    } = self;
                    let by = out.signum() * (out.abs() * 0.6).clamp(6.0, 400.0);
                    view.scroll(cx.r, &mut docs[*active], by);
                    let y = y.clamp(a.y, a.bottom() - 1.0);
                    self.select_to(cx, x, y);
                }
            }
            Ev::Timer(_) | Ev::Posted(_) | Ev::Hidden | Ev::KeyUp(_) => return false,
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => return self.down(cx, (x, y), id, button, clicks),
            Ev::Move { x, y } => match self.drag {
                Drag::None => return false,
                Drag::Select(_) => {
                    let a = self.view.area;
                    if y < a.y || y > a.bottom() {
                        cx.timer(T_DRAG, 30);
                    } else {
                        self.select_to(cx, x, y);
                        self.wake_caret(cx);
                    }
                }
                Drag::Scroll(_) => self.scroll_bar(cx, y),
                Drag::Across(grip) => {
                    let a = self.view.area;
                    let room = a.w - self.hbar.w;
                    let whole = self.view.widest + 40.0 - a.w;
                    if room > 0.0 {
                        let part = ((x - grip - a.x) / room).clamp(0.0, 1.0);
                        self.doc().dx = part * whole;
                    }
                }
                Drag::Field(_) => return self.field().is_some_and(|f| f.moved(x, cx)),
                Drag::Tab(i) => {
                    // Over another tab, it takes its place.
                    let over = self.tabs.iter().position(|r| r.contains(x, r.y + 1.0));
                    if let Some(j) = over.filter(|&j| j != i && j < self.docs.len()) {
                        let from = self.tabs[i];
                        let to = self.tabs[j];
                        let past = if j > i {
                            x > to.right() - from.w.min(to.w)
                        } else {
                            x < to.x + from.w.min(to.w)
                        };
                        if past {
                            let d = self.docs.remove(i);
                            self.docs.insert(j, d);
                            self.active = j;
                            self.drag = Drag::Tab(j);
                            self.keep_soon(cx);
                        }
                    }
                }
            },
            Ev::Up { .. } | Ev::Leave => {
                cx.stop(T_DRAG);
                if let Some(f) = self.field() {
                    f.release();
                }
                if std::mem::replace(&mut self.drag, Drag::None) == Drag::None {
                    return false;
                }
            }
            Ev::Click(id) => self.click(cx, id),
            Ev::Wheel {
                y, notches, across, ..
            } => self.wheel(cx, y, notches, across),
            Ev::Key(vk) => return self.key(cx, vk),
            Ev::Char(c) => self.char(cx, c),
            Ev::Close => {
                // Nothing is asked: what is not saved is kept.
                if let Err(e) = self.keep(cx, true)
                    && !self.warned
                    && self.docs.iter().any(Doc::dirty)
                {
                    self.warned = true;
                    let text = format!(
                        "What is not saved can't be kept: {e}. Save it, or close again to lose it."
                    );
                    self.say(cx, text, true);
                    return true;
                }
                self.kept = true;
                return false;
            }
            Ev::End => {
                if !self.kept {
                    let _ = self.keep(cx, true);
                }
                self.finish(cx);
            }
        }
        true
    }
}

impl Notepad {
    /// The menu of the text.
    fn edit_menu(&self) -> Vec<Entry> {
        let sel = !self.docs[self.active].selection().is_empty();
        vec![
            maybe(M_CUT, '\u{E8C6}', "Cut\tCtrl+X", sel),
            maybe(M_COPY, '\u{E8C8}', "Copy\tCtrl+C", sel),
            item(M_PASTE, '\u{E77F}', "Paste\tCtrl+V"),
            maybe(M_DELETE, '\u{E74D}', "Delete\tDel", sel),
            Entry::Separator,
            item(M_ALL, '\u{E8B3}', "Select all\tCtrl+A"),
        ]
    }

    /// The word at a place, when it is wrong.
    fn wrong_at(&mut self, at: usize) -> Option<Range<usize>> {
        let Self {
            speller,
            docs,
            active,
            ..
        } = self;
        let t = &docs[*active].text;
        let line = t.line_of(at);
        let (a, b) = (t.line_start(line), t.line_end(line));
        if b - a > 4096 {
            return None;
        }
        let s = speller.as_mut()?;
        let r = s.wrong(&t.slice(a..b)).iter();
        r.map(|r| a + r.start..a + r.end)
            .find(|r| (r.start..=r.end).contains(&at))
    }

    /// The menu of a word that is wrong, now that it is known what it could have been.
    fn wrong_menu(&mut self, cx: &mut Cx<'_>, word: &str, instead: Vec<String>) {
        let Some((r, at, v)) = &mut self.wrong else {
            return;
        };
        let t = &self.docs[self.active].text;
        if r.end > t.len() || t.slice(r.clone()) != word {
            return;
        }
        let mut m: Vec<Entry> = instead
            .iter()
            .enumerate()
            .map(|(i, w)| item(M_INSTEAD + i, ' ', w))
            .collect();
        if !m.is_empty() {
            m.push(Entry::Separator);
        }
        *v = instead;
        let at = *at;
        m.extend([
            item(M_ADD, '\u{E82D}', "Add to dictionary"),
            item(M_IGNORE, '\u{E711}', "Ignore this word"),
            Entry::Separator,
        ]);
        m.extend(self.edit_menu());
        cx.menu(m, at);
    }

    fn down(
        &mut self,
        cx: &mut Cx<'_>,
        (x, y): (f32, f32),
        id: Option<Id>,
        button: Button,
        clicks: u32,
    ) -> bool {
        let Some(id) = id else { return false };
        if self.ask.is_some() {
            return id.0 != ASK;
        }
        match (id, button) {
            ((TAB, i) | (TAB_X, i), Button::Middle) => {
                if let Some(d) = self.docs.get(i) {
                    let id = d.id;
                    self.close_tab(cx, id);
                }
            }
            (EDITOR, Button::Right) => {
                let at = self.place(cx, x, y);
                let d = self.doc();
                let sel = d.selection();
                if sel.is_empty() || !sel.contains(&at) {
                    d.select(at..at);
                }
                self.focus = Focus::Text;
                self.typing = false;
                // The menu of a word that is wrong opens when the dictionary said what it
                // could have been.
                if let (Some(r), Some(s)) = (self.wrong_at(at), &self.speller) {
                    let word = self.docs[self.active].text.slice(r.clone());
                    s.instead(&word);
                    self.wrong = Some((r, (x, y), Vec::new()));
                } else {
                    cx.menu(self.edit_menu(), (x, y));
                }
            }
            (_, Button::Right | Button::Middle) => return false,
            (EDITOR, _) => {
                if self.docs[self.active].state == State::Ready {
                    self.press(cx, x, y, clicks);
                }
            }
            (SCROLL, _) => {
                let on = y >= self.vbar.y && y < self.vbar.bottom();
                let grip = if on {
                    y - self.vbar.y
                } else {
                    self.vbar.h / 2.0
                };
                self.drag = Drag::Scroll(grip);
                self.scroll_bar(cx, y);
            }
            (ACROSS, _) => self.drag = Drag::Across(x - self.hbar.x),
            (FIND | WITH | LINE, _) => {
                self.focus = match id {
                    FIND => Focus::Find,
                    WITH => Focus::With,
                    _ => Focus::Line,
                };
                self.drag = Drag::Field(self.focus);
                if let Some(f) = self.field() {
                    f.press(x, clicks, cx);
                }
            }
            ((TAB, i), _) => {
                self.activate(cx, i);
                self.drag = Drag::Tab(i);
            }
            ((MENU | STATUS, _), _) => return self.open_menu(cx, id),
            _ => return false,
        }
        true
    }

    fn key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        if self.ask.is_some() {
            match vk {
                k if k == VK_ESCAPE.0 => self.ask = None,
                k if k == VK_RETURN.0 => self.click(cx, (ASK, 0)),
                _ => return false,
            }
            return true;
        }
        if self.command_key(cx, vk) {
            return true;
        }
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        if self.focus != Focus::Text {
            match vk {
                k if k == VK_ESCAPE.0 => {
                    self.close_find();
                    self.wake_caret(cx);
                }
                k if k == VK_RETURN.0 => match self.focus {
                    Focus::Line => {
                        let f = self.line.take();
                        self.focus = Focus::Text;
                        if let Some(n) = f.and_then(|f| f.text.trim().parse().ok()) {
                            self.go_to_line(cx, n);
                        }
                    }
                    Focus::With => self.replace(cx),
                    _ => self.seek(cx, if shift { Go::Back } else { Go::Next }),
                },
                k if k == VK_TAB.0 => {
                    self.focus = match self.focus {
                        Focus::Find if self.find.replace => Focus::With,
                        Focus::With => Focus::Find,
                        f => f,
                    };
                }
                _ => {
                    let Some(f) = self.field() else { return false };
                    let before = f.text.len();
                    if !f.key(vk, cx) {
                        return false;
                    }
                    let edited = f.text.len() != before;
                    if edited && self.focus == Focus::Find {
                        self.seek(cx, Go::Type);
                    }
                }
            }
            return true;
        }
        if self.caret_key(cx, vk) {
            return true;
        }
        match vk {
            // The menu key, or Shift+F10.
            0x5D | 0x79 if vk == 0x5D || shift => {
                let Self {
                    view, docs, active, ..
                } = self;
                let c = view.caret_rect(cx.r, &mut docs[*active]);
                let at = c.map_or((view.area.x, view.area.y), |c| (c.x, c.bottom()));
                cx.menu(self.edit_menu(), at);
            }
            k if k == VK_ESCAPE.0 && self.find.open => self.close_find(),
            k if k == VK_BACK.0 && !cx.mods.alt => self.delete(cx, false, ctrl),
            0x2E if shift => self.copy(cx, true),
            0x2E => self.delete(cx, true, ctrl),
            k if k == VK_INSERT.0 && ctrl => self.copy(cx, false),
            k if k == VK_INSERT.0 && shift => self.paste(cx),
            k if k == VK_TAB.0 && self.can_edit() => {
                let d = self.doc();
                let r = d.selection();
                let several = d.text.line_of(r.start) != d.text.line_of(r.end);
                if shift || several {
                    d.indent(shift);
                    self.moved(cx, true);
                } else {
                    self.type_text(cx, "\t", How::Type);
                }
            }
            k if k == VK_RETURN.0 => {
                let eol = self.doc().eol.typed();
                self.type_text(cx, eol, How::Other);
            }
            0x41 if ctrl => self.command(cx, M_ALL),
            0x43 if ctrl => self.copy(cx, false),
            0x58 if ctrl => self.copy(cx, true),
            0x56 if ctrl => self.paste(cx),
            0x5A if ctrl && shift => self.command(cx, M_REDO),
            0x5A if ctrl => self.command(cx, M_UNDO),
            0x59 if ctrl => self.command(cx, M_REDO),
            _ => return false,
        }
        true
    }

    fn char(&mut self, cx: &mut Cx<'_>, c: char) {
        if self.ask.is_some() {
            return;
        }
        let focus = self.focus;
        if let Some(f) = self.field() {
            let digits = focus == Focus::Line && !c.is_control() && !c.is_ascii_digit();
            if !digits && f.char(c, cx.win) && focus == Focus::Find {
                self.seek(cx, Go::Type);
            }
            return;
        }
        if c.is_control() {
            return;
        }
        self.place_ime(cx);
        self.type_text(cx, c.encode_utf8(&mut [0; 4]), How::Type);
    }

    /// Where an input method's window opens.
    fn place_ime(&mut self, cx: &Cx<'_>) {
        let Some(win) = cx.win else { return };
        let Self {
            view, docs, active, ..
        } = self;
        if let Some(c) = view.caret_rect(cx.r, &mut docs[*active]) {
            let d = win.dpi();
            crow_win32::ime::place(win, dpi::to_px(c.x, d), dpi::to_px(c.y, d));
        }
    }
}

fn run(files: Vec<PathBuf>) -> crow_win32::Result<()> {
    let files: Vec<PathBuf> = files
        .into_iter()
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect();
    let class = if crow_win32::elevation::elevated() {
        CLASS_ADMIN
    } else {
        CLASS
    };
    let dir = session::folder();
    // One window: files go to the one that is open. Of several that start at once, and while
    // one is still closing, the others wait: two would undo what the other keeps.
    let mut only = None;
    if std::env::var_os("CROWSHELL_TEST_MONITOR").is_none() {
        for _ in 0..300 {
            if let Some(open) = Hwnd::find_by_class(class)
                && let Some(dir) = &dir
                && session::ask(dir, &files).is_ok()
            {
                open.post(crow_win32::msg::register(OPEN), 0, 0);
                open.activate();
                return Ok(());
            }
            only = Only::one(&format!("Local\\{class}"), 100);
            if only.is_some() {
                break;
            }
        }
    }
    let _only = only;
    let r = Renderer::new()?;
    let n = Notepad::new(&r, dir, files)?;
    let o = app::Options {
        class,
        title: "Notepad".into(),
        size: SIZE,
        min: (420.0, 260.0),
        caption: TITLE_H,
        backend: Backend::Software,
    };
    app::run(o, r, n)
}

/// A picture of Notepad with a file open.
fn snapshot(out: &str, files: &[String]) -> crow_win32::Result<()> {
    let var = |n: &str| std::env::var(n).ok();
    let r = Renderer::new()?;
    let mut n = Notepad::new(&r, None, files.iter().map(PathBuf::from).collect())?;
    n.view.numbers = var("CROWSHELL_SNAPSHOT_NUMBERS").is_some();
    n.view.wrap = var("CROWSHELL_SNAPSHOT_NOWRAP").is_none();
    app::snapshot(out, SIZE, &r, &mut n, |d| {
        let started = std::time::Instant::now();
        d.tell(Ev::Start);
        println!("opened in {:?}", started.elapsed());
        let _ = d.draw();
        if var("CROWSHELL_SNAPSHOT_SPELL").is_some() {
            d.app.speller = Some(Speller::start("", None));
        }
        if let Some(t) = var("CROWSHELL_SNAPSHOT_TYPE") {
            d.type_text(&t);
        }
        if d.app.speller.is_some() {
            d.app.typing = false;
            let _ = d.draw();
            std::thread::sleep(std::time::Duration::from_secs(2));
            d.tell(Ev::Ready);
        }
        if let Some(line) = var("CROWSHELL_SNAPSHOT_LINE") {
            d.mods.ctrl = true;
            d.tell(Ev::Key(b'G'.into()));
            d.mods.ctrl = false;
            d.type_text(&line);
            d.tell(Ev::Key(VK_RETURN.0));
        }
        if let Some(t) = var("CROWSHELL_SNAPSHOT_FIND") {
            d.mods.ctrl = true;
            d.tell(Ev::Key(b'H'.into()));
            d.mods.ctrl = false;
            let started = std::time::Instant::now();
            d.type_text(&t);
            println!("found in {:?}", started.elapsed());
            let _ = d.draw();
        }
    })
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let result = match app::snapshot_arg(&mut args) {
        Some(out) => snapshot(&out, &args),
        None => run(args.iter().map(PathBuf::from).collect()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    /// A file on a share that can't be reached is no new file: typed into and saved when the
    /// share is back, it would take the place of what is there. Only a file that its folder
    /// doesn't have is a new one.
    #[test]
    fn a_share_that_is_gone_is_no_new_file() {
        use std::io::Error;
        assert!(super::not_there(&Error::from_raw_os_error(2)));
        // ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_PATH_NOT_FOUND: Rust takes them all for
        // "not found".
        for gone in [53, 67, 3] {
            assert!(!super::not_there(&Error::from_raw_os_error(gone)), "{gone}");
        }
        assert!(!super::not_there(&Error::from_raw_os_error(5)));
    }

    use super::*;

    /// Types, edits and finds as a user would, without a window.
    #[test]
    fn used_like_a_user_would() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut n = Notepad::new(&r, None, Vec::new()).unwrap();
        let out = std::env::temp_dir().join(format!("crow-notepad-{}.png", std::process::id()));
        app::snapshot(&out.to_string_lossy(), (700.0, 400.0), &r, &mut n, |d| {
            let all = |d: &app::Driver<'_, Notepad>| {
                let t = &d.app.docs[d.app.active].text;
                t.slice(0..t.len())
            };
            let ctrl = |d: &mut app::Driver<'_, Notepad>, vk: u16| {
                d.mods.ctrl = true;
                d.tell(Ev::Key(vk));
                d.mods.ctrl = false;
            };
            d.type_text("one cat");
            d.tell(Ev::Key(VK_RETURN.0));
            d.type_text("two cats");
            assert_eq!(all(d), "one cat\r\ntwo cats");
            ctrl(d, VK_BACK.0);
            assert_eq!(all(d), "one cat\r\ntwo ");
            ctrl(d, b'Z'.into());
            assert_eq!(all(d), "one cat\r\ntwo cats");
            ctrl(d, VK_HOME.0);
            d.mods.shift = true;
            d.tell(Ev::Key(VK_END.0));
            d.mods.shift = false;
            d.type_text("ONE CAT");
            assert_eq!(all(d), "ONE CAT\r\ntwo cats");
            // Find and replace.
            ctrl(d, b'H'.into());
            d.type_text("cat");
            let found = d.app.find.found.clone().unwrap();
            assert_eq!(found.total, 2);
            d.tell(Ev::Key(VK_TAB.0));
            d.type_text("dog");
            let _ = d.draw();
            d.click((FIND_BTN, 8));
            assert_eq!(all(d), "ONE dog\r\ntwo dogs");
            d.tell(Ev::Key(VK_ESCAPE.0));
            // Selecting with the mouse, by words.
            let _ = d.draw();
            let a = d.app.view.area;
            let at = (a.x + 3.0, a.y + 4.0);
            let press = |clicks| Ev::Down {
                x: at.0,
                y: at.1,
                id: Some(EDITOR),
                button: Button::Left,
                clicks,
            };
            d.tell(press(2));
            let d0 = &d.app.docs[0];
            assert_eq!(d0.text.slice(d0.selection()), "ONE");
            d.tell(press(3));
            let d0 = &d.app.docs[0];
            assert_eq!(d0.text.slice(d0.selection()), "ONE dog\r\n");
            d.tell(Ev::Leave);
            // Another tab; closing this one asks.
            ctrl(d, b'N'.into());
            assert_eq!(d.app.docs.len(), 2);
            ctrl(d, VK_TAB.0);
            ctrl(d, b'W'.into());
            assert!(d.app.ask.is_some());
            let _ = d.draw();
            d.click((ASK, 1));
            assert_eq!(d.app.docs.len(), 1);
            assert_eq!(all(d), "");
        })
        .unwrap();
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn a_diary_goes_on() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let name = format!("crow-notepad-log-{}", std::process::id());
        let file = std::env::temp_dir().join(&name).with_extension("txt");
        std::fs::write(&file, ".LOG\r\nfirst").unwrap();
        // By its name without the ending.
        let mut n = Notepad::new(&r, None, vec![file.with_extension("")]).unwrap();
        let out = file.with_extension("png");
        app::snapshot(&out.to_string_lossy(), (700.0, 400.0), &r, &mut n, |d| {
            d.tell(Ev::Start);
            let doc = &d.app.docs[0];
            assert_eq!(doc.path.as_ref(), Some(&file));
            let text = doc.text.slice(0..doc.text.len());
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines[..2], [".LOG", "first"]);
            assert_eq!(lines.len(), 3);
            assert!(text.ends_with("\r\n") && doc.dirty() && doc.caret == text.len());
            // It is closed, and there again.
            d.mods.ctrl = true;
            d.tell(Ev::Key(b'W'.into()));
            let _ = d.draw();
            d.click((ASK, 1));
            assert!(d.app.docs[0].path.is_none());
            d.mods.shift = true;
            d.tell(Ev::Key(b'T'.into()));
            assert_eq!(d.app.docs[0].path.as_ref(), Some(&file));
        })
        .unwrap();
        let _ = std::fs::remove_file(out);
        let _ = std::fs::remove_file(file);
    }

    /// Nothing is lost: not what another program wrote, not what can't be kept.
    #[test]
    fn what_is_written_is_not_lost() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-notepad-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        // A file where the folder would be.
        let nowhere = dir.join("not a folder");
        std::fs::write(&nowhere, "").unwrap();
        let read = || std::fs::read_to_string(&file).unwrap();
        let mut n = Notepad::new(&r, Some(nowhere), vec![file.clone()]).unwrap();
        let out = dir.join("x.png");
        app::snapshot(&out.to_string_lossy(), (700.0, 400.0), &r, &mut n, |d| {
            let save = |d: &mut app::Driver<'_, Notepad>| {
                d.mods.ctrl = true;
                d.tell(Ev::Key(b'S'.into()));
                d.mods.ctrl = false;
                d.tell(Ev::Ready);
            };
            d.tell(Ev::Start);
            d.type_text("two ");
            save(d);
            assert_eq!(read(), "two one");
            assert!(!d.app.docs[0].dirty() && d.app.saving.is_empty());
            d.type_text("three ");
            let f = std::fs::File::options().write(true).open(&file).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(9))
                .unwrap();
            drop(f);
            save(d);
            assert_eq!(read(), "two one");
            assert!(d.app.docs[0].changed_outside);
            // Closing can't keep it either: that is said once.
            assert!(d.tell(Ev::Close));
            save(d);
            assert_eq!(read(), "two three one");
            d.type_text("four ");
            assert!(!d.tell(Ev::Close));
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(plural(1, "line", "lines"), "1 line");
    }
}
