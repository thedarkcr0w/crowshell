//! CrowShell Write: what WordPad was for. Letters and other short texts, with fonts, sizes,
//! colors, alignment, lists and pictures, in .rtf files (and plain .txt ones).
//!
//! What a file has that Write does not keep (tables, headers) is told before it is saved
//! over. Pictures (PNG, JPEG, BMP, GIF, TIFF; pasted, dropped or put in with the toolbar's
//! button) are characters of the text: a click selects one, its corners make it larger or
//! smaller, and they are saved in the .rtf as PNG or JPEG. Windows metafiles (what WordPad
//! saved pictures as) are drawn by GDI and kept as they came.
//!
//! Keys: Ctrl+B/I/U bold, italic, underline; Ctrl+L/E/R/J alignment; Ctrl+Shift+L a list;
//! Ctrl+Shift+, and . the size; Ctrl+Shift+F the font (as in Word); Ctrl+Shift+K the color of
//! the letters (the arrows, Enter; Tab: the color behind them); Ctrl+F find, F3 next, Ctrl+H
//! replace; Ctrl+N/O/S, Shift+S (or F12); Ctrl+Z/Y; Ctrl+Shift+V pastes only the text; Ctrl+Up
//! and Down go by paragraphs; F5 the time and date; Ctrl+wheel zooms.
//!
//! ```text
//! crowshell-write [file.rtf]
//! crowshell-write --snapshot out.png [file]    # CROWSHELL_SNAPSHOT_DEMO=1 writes something
//! ```
//!
//! Known gaps: no tables or page breaks; pictures of Macs and OS/2 are kept and saved but shown
//! as boxes; a first line's indent is kept but not shown; no .docx.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod file;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
mod html;
mod model;
mod page;
mod picture;
mod rtf;
mod sheets;
mod shown;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Backend, Color, Rect, Renderer};
use crow_theme::window::BORDER;
use crow_theme::{ACCENT, AMBER, FAINT, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_ui::menu::Entry;
use crow_win32::cursor::Cursor;
use crow_win32::files::Known;
use crow_win32::msg::*;
use crow_win32::{console, dpi};

use file::{Format, Loaded};
use model::{Align, Doc, How, List, Pos, Rgb, STEP};
use page::Page;
use picture::Picture;
use shown::Shown;

const CLASS: &str = "CrowShell.Write";
const SIZE: (f32, f32) = (980.0, 760.0);
const TITLE_H: f32 = 42.0;
const TOOLS_H: f32 = 44.0;
const STATUS_H: f32 = 30.0;

const FILE: Id = (1, 0);
const DO: u16 = 2;
const PAPER: Id = (3, 0);
const SCROLL: Id = (4, 0);
const FONT: Id = (5, 0);
const POINTS: Id = (6, 0);
const ALIGN: u16 = 7;
const COLOR: u16 = 8;
const CARD: Id = (9, 0);
const ASK: u16 = 10;
const FIND: Id = (11, 0);
const FIND_BTN: u16 = 12;
const ZOOM: Id = (13, 0);
const WITH: Id = (14, 0);

const C_NEW: usize = 1;
const C_OPEN: usize = 2;
const C_SAVE: usize = 3;
const C_SAVE_AS: usize = 4;
const C_EXIT: usize = 5;
const C_PRINT: usize = 6;
const C_UNDO: usize = 10;
const C_REDO: usize = 11;
const C_CUT: usize = 12;
const C_COPY: usize = 13;
const C_PASTE: usize = 14;
const C_PASTE_TEXT: usize = 15;
const C_ALL: usize = 16;
const C_DELETE: usize = 17;
const C_FIND: usize = 18;
const C_REPLACE: usize = 19;
const C_BOLD: usize = 20;
const C_ITALIC: usize = 21;
const C_UNDERLINE: usize = 22;
const C_STRIKE: usize = 23;
const C_BULLETS: usize = 24;
const C_NUMBERS: usize = 25;
const C_LESS: usize = 26;
const C_MORE: usize = 27;
const C_COLOR: usize = 28;
const C_BACK: usize = 29;
const C_LARGER: usize = 30;
const C_SMALLER: usize = 31;
const C_DATE: usize = 32;
const C_PICTURE: usize = 33;
/// The selected picture as large as it is.
const C_PICTURE_SIZE: usize = 34;
/// The list of fonts, from the keyboard.
const C_FONTS: usize = 35;
/// The colors of the letters, chosen with the keyboard.
const C_COLOR_KEYS: usize = 36;
const C_SPACING: usize = 40;
const C_FONT: usize = 100;
const C_POINTS: usize = 200;
const C_RECENT: usize = 300;

const T_BLINK: usize = 1;
const T_NOTE: usize = 2;
const T_DRAG: usize = 3;
/// Keeping what is not saved, a moment after it changed.
const T_KEEP: usize = 4;
const KEEP_MS: u32 = 4000;
const BLINK_MS: u32 = 530;
const BLINKS: u32 = 12;

const POINT_SIZES: [u16; 16] = [8, 9, 10, 11, 12, 14, 16, 18, 20, 22, 24, 28, 36, 48, 60, 72];
const SPACINGS: [u16; 4] = [100, 115, 150, 200];

/// The fonts offered, as far as they are there.
const FONTS: [&str; 24] = [
    "Aptos",
    "Arial",
    "Bahnschrift",
    "Calibri",
    "Cambria",
    "Candara",
    "Cascadia Mono",
    "Century Gothic",
    "Comic Sans MS",
    "Consolas",
    "Constantia",
    "Corbel",
    "Courier New",
    "Franklin Gothic Medium",
    "Garamond",
    "Georgia",
    "Impact",
    "Ink Free",
    "Palatino Linotype",
    "Segoe Print",
    "Segoe UI",
    "Tahoma",
    "Times New Roman",
    "Verdana",
];

const COLORS: [Rgb; 20] = [
    [0, 0, 0],
    [89, 89, 89],
    [127, 127, 127],
    [192, 0, 0],
    [255, 0, 0],
    [255, 127, 39],
    [255, 192, 0],
    [0, 130, 60],
    [0, 112, 192],
    [112, 48, 160],
    [255, 255, 255],
    [217, 217, 217],
    [255, 204, 204],
    [255, 224, 178],
    [255, 255, 0],
    [204, 255, 153],
    [153, 255, 255],
    [189, 215, 255],
    [225, 190, 255],
    [255, 190, 230],
];

/// What is done once unsaved changes are dealt with.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Then {
    Close,
    New,
    Choose,
    Open(PathBuf),
}

/// A question over the window.
enum Ask {
    Unsaved(Then),
    /// Saving it takes something from the file.
    Lossy(PathBuf, String),
}

enum Done {
    Loaded(PathBuf, Result<Loaded, String>),
    Chosen(PathBuf),
    SaveTo(Option<PathBuf>),
    /// It was saved (when the file was written then), or not.
    Saved(PathBuf, u64, Result<Option<std::time::SystemTime>, String>),
    /// Not saved: another program wrote the file since it was read (when).
    Changed(std::time::SystemTime),
    /// A picture to put in, read from a file or the clipboard.
    Picture(Result<Picture, String>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    None,
    /// Selecting, from the word (or paragraph) it began with.
    Select(Pos, Pos),
    Scroll(f32),
    Field,
    /// A picture's corner, taken to make it larger or smaller: where it is, which corner,
    /// where it was and where it would be now.
    Resize {
        at: Pos,
        corner: usize,
        from: Rect,
        to: Rect,
    },
}

/// What colors are chosen for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Colors {
    None,
    Letters,
    Behind,
}

/// Where an arrow key goes on the color card from `at`: "Automatic" (`COLORS.len()`) is
/// above two rows of ten; Left and Right go through them all in a line.
fn color_step(at: usize, vk: u16) -> usize {
    let first = COLORS.len();
    let row = 10;
    match vk {
        k if k == VK_LEFT.0 => match at {
            a if a == first => first,
            0 => first,
            a => a - 1,
        },
        k if k == VK_RIGHT.0 => match at {
            a if a == first => 0,
            a => (a + 1).min(first - 1),
        },
        k if k == VK_UP.0 => match at {
            a if a < row || a == first => first,
            a => a - row,
        },
        k if k == VK_DOWN.0 => match at {
            a if a == first => 0,
            a if a + row < first => a + row,
            a => a,
        },
        _ => at,
    }
}

struct Write {
    doc: Doc,
    page: Page,
    shown: Shown,
    path: Option<PathBuf>,
    /// When the file was written last, as far as is known.
    stamp: Option<std::time::SystemTime>,
    format: Format,
    /// What the file has that is not kept.
    lost: Vec<&'static str>,
    /// The user knows.
    told: bool,
    dir: Option<PathBuf>,
    draft: Option<crow_ui::draft::Draft>,
    /// How often it was kept, of which version it is, and whether another is on its way.
    drafts: u64,
    drafted: Option<u64>,
    drafting: bool,
    recent: Vec<PathBuf>,
    opening: Option<PathBuf>,
    fonts: Vec<String>,
    drag: Drag,
    goal: Option<f32>,
    colors: Colors,
    /// Which color of the card the keyboard is on (`COLORS.len()`: "Automatic" or "None"),
    /// if it went there.
    color_key: Option<usize>,
    /// The Space that chose a color types nothing.
    ate_space: bool,
    ask: Option<Ask>,
    then: Option<Then>,
    find: Option<Field>,
    /// What it is replaced with, and whether the keyboard is there.
    with: Option<Field>,
    in_with: bool,
    missing: bool,
    focused: bool,
    caret_on: bool,
    blink: u32,
    busy: bool,
    /// A save is being written; and one asked for meanwhile, which waits for it (where it is
    /// to be written, and whether what would be lost was asked about).
    saving: bool,
    again: Option<(PathBuf, bool)>,
    note: Option<(String, bool)>,
    done: (Sender<Done>, Receiver<Done>),
    thumb: Rect,
    title: String,
    /// It was closed as the user wished.
    closed: bool,
}

/// When a file was written last.
fn written(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

fn item(id: usize, glyph: char, label: &str) -> Entry {
    Entry::Item {
        id,
        glyph,
        label: label.into(),
        danger: false,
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

impl Write {
    fn new(r: &Renderer, dir: Option<PathBuf>, opening: Option<PathBuf>) -> Self {
        let there = r.font_families().unwrap_or_default();
        let fonts = FONTS
            .iter()
            .filter(|f| there.iter().any(|t| t.0.eq_ignore_ascii_case(f)))
            .map(|f| (*f).to_string())
            .collect();
        let kept = dir.as_deref().map(file::kept).unwrap_or_default();
        let mut page = Page::new();
        page.zoom = kept.zoom;
        Self {
            doc: Doc::default(),
            page,
            shown: Shown::new(None),
            path: None,
            stamp: None,
            format: Format::Rtf,
            lost: Vec::new(),
            told: false,
            dir,
            draft: None,
            drafts: 0,
            drafted: None,
            drafting: false,
            recent: kept.recent,
            opening,
            fonts,
            drag: Drag::None,
            goal: None,
            colors: Colors::None,
            color_key: None,
            ate_space: false,
            ask: None,
            then: None,
            find: None,
            with: None,
            in_with: false,
            missing: false,
            focused: true,
            caret_on: true,
            blink: 0,
            busy: false,
            saving: false,
            again: None,
            note: None,
            done: channel(),
            thumb: Rect::default(),
            title: String::new(),
            closed: false,
        }
    }

    fn say(&mut self, cx: &Cx<'_>, text: impl Into<String>, bad: bool) {
        self.note = Some((text.into(), bad));
        cx.timer(T_NOTE, if bad { 9000 } else { 3000 });
    }

    fn name(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            None => "Untitled".into(),
        }
    }

    fn retitle(&mut self, cx: &Cx<'_>) {
        let mark = if self.doc.dirty() { "• " } else { "" };
        let t = format!("{mark}{} - Write", self.name());
        if t != self.title {
            cx.title(&t);
            self.title = t;
        }
        if !self.doc.dirty() {
            if self.drafted.take().is_some() {
                self.forget();
            }
        } else if !self.drafting && self.drafted != Some(self.doc.version()) {
            self.drafting = true;
            cx.timer(T_KEEP, KEEP_MS);
        }
    }

    // --- What is kept ---

    /// Keeps what is not saved, on a worker or (`now`) at once.
    fn keep_draft(&mut self, cx: &Cx<'_>, now: bool) {
        cx.stop(T_KEEP);
        self.drafting = false;
        if !self.doc.dirty() {
            return;
        }
        let Some(d) = self.draft.clone() else { return };
        self.drafts += 1;
        self.drafted = Some(self.doc.version());
        let n = self.drafts;
        if now {
            d.keep(n, &file::bytes(&self.doc.paras, Format::Rtf));
        } else {
            // Written there: the pictures in it are megabytes of letters.
            let paras = self.paras();
            cx.work(&self.done.0, move || {
                d.keep(n, &file::bytes(&paras, Format::Rtf));
                None
            });
        }
    }

    /// A copy of the paragraphs for a worker (the pictures in them are shared).
    fn paras(&self) -> Vec<model::Para> {
        self.doc.paras.iter().map(|p| (**p).clone()).collect()
    }

    /// Nothing is unsaved any more.
    fn forget(&mut self) {
        if let Some(d) = &self.draft {
            d.clear(self.drafts);
        }
        self.drafts += 1;
    }

    // --- Files ---

    /// Does something that this document would be gone by, after asking.
    fn first_save(&mut self, cx: &mut Cx<'_>, then: Then) {
        if self.doc.dirty() {
            self.ask = Some(Ask::Unsaved(then));
        } else {
            self.go_on(cx, then);
        }
    }

    fn go_on(&mut self, cx: &mut Cx<'_>, then: Then) {
        match then {
            Then::Close => {
                self.closed = true;
                cx.close();
            }
            Then::New => self.become_(Doc::default(), None, Format::Rtf, Vec::new(), None),
            Then::Choose => self.ask_open(cx),
            Then::Open(p) => self.open(cx, p),
        }
        self.retitle(cx);
    }

    fn become_(
        &mut self,
        doc: Doc,
        path: Option<PathBuf>,
        format: Format,
        lost: Vec<&'static str>,
        stamp: Option<std::time::SystemTime>,
    ) {
        self.doc = doc;
        self.stamp = stamp;
        self.path = path;
        self.format = format;
        self.lost = lost;
        self.told = false;
        self.page.scroll = 0.0;
        self.goal = None;
        self.shown.clear();
    }

    fn open(&mut self, cx: &mut Cx<'_>, path: PathBuf) {
        let path = std::path::absolute(&path).unwrap_or(path);
        self.busy = true;
        cx.work(&self.done.0, move || {
            let r = file::load(&path);
            Some(Done::Loaded(path, r))
        });
        if cx.win.is_none() {
            self.ready(cx);
        }
    }

    fn ask_open(&self, cx: &Cx<'_>) {
        let owner = cx.win.map(|w| w.hwnd());
        let folder = self.folder();
        cx.work(&self.done.0, move || {
            let kinds = [("Rich text and text", "*.rtf;*.txt"), ("All files", "*.*")];
            let f = crow_win32::pick::open(owner, &kinds, folder.as_deref(), false);
            f.into_iter().next().map(Done::Chosen)
        });
    }

    fn folder(&self) -> Option<PathBuf> {
        match &self.path {
            Some(p) => p.parent().map(Path::to_path_buf),
            None => crow_win32::files::known_folder(Known::Documents).map(PathBuf::from),
        }
    }

    fn ask_where(&self, cx: &Cx<'_>) {
        let owner = cx.win.map(|w| w.hwnd());
        let folder = self.folder();
        let name = match &self.path {
            Some(p) => p.file_name().unwrap_or_default().to_string_lossy().into(),
            None => file::suggestion(&self.doc),
        };
        cx.work(&self.done.0, move || {
            let kinds = [("Rich text", "*.rtf"), ("Text", "*.txt")];
            let p = crow_win32::pick::save(owner, &kinds, folder.as_deref(), &name, "rtf");
            Some(Done::SaveTo(p))
        });
    }

    fn save(&mut self, cx: &mut Cx<'_>) {
        match self.path.clone() {
            Some(p) => self.save_to(cx, p, false),
            None => self.ask_where(cx),
        }
    }

    fn save_to(&mut self, cx: &mut Cx<'_>, path: PathBuf, sure: bool) {
        // Two at once would both write the file, and the second would take the first for
        // another program's change.
        if self.saving {
            self.again = Some((path, sure));
            return;
        }
        let same = self.path.as_deref() == Some(&path);
        let format = match file::is_text(&path) {
            false => Format::Rtf,
            true if same => self.format,
            true => Format::Utf8 {
                lf: false,
                bom: false,
            },
        };
        if !sure {
            let gone = if format != Format::Rtf && !self.doc.plain() {
                Some("A text file has no fonts, sizes, colors, lists or pictures. Only the text would be saved.".into())
            } else if same && !self.told && !self.lost.is_empty() {
                Some(format!(
                    "This file has things Write does not keep: {}. They would be gone from it.",
                    self.lost.join(", ")
                ))
            } else {
                None
            };
            if let Some(text) = gone {
                self.ask = Some(Ask::Lossy(path, text));
                return;
            }
        }
        let version = self.doc.version();
        let paras = self.paras();
        self.format = format;
        self.busy = true;
        self.saving = true;
        // Another program's changes are not written over before that was said: that is looked
        // at where the file is written (a share that is gone keeps whoever looks waiting).
        let read = self.stamp.filter(|_| same);
        let doing = crow_ui::doing::Doing::begin();
        cx.work(&self.done.0, move || {
            let _doing = doing;
            if let Some(read) = read
                && let Some(now) = written(&path)
                && now != read
            {
                return Some(Done::Changed(now));
            }
            let bytes = file::bytes(&paras, format);
            let r = file::save(&path, &bytes).map(|()| written(&path));
            Some(Done::Saved(path, version, r))
        });
    }

    fn remember(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(10);
        self.keep();
    }

    fn keep(&self) {
        if let Some(dir) = &self.dir {
            file::keep(dir, &self.recent, self.page.zoom);
        }
    }

    fn ready(&mut self, cx: &mut Cx<'_>) {
        while let Ok(done) = self.done.1.try_recv() {
            match done {
                Done::Loaded(path, r) => {
                    self.busy = false;
                    match r {
                        Ok(l) => {
                            let doc = Doc::of(l.paras);
                            let mut what = l.lost.clone();
                            if doc.pictures().any(|(_, p)| !p.shown()) {
                                what.push("pictures of Macs and OS/2 (kept, shown as boxes)");
                            }
                            if !what.is_empty() {
                                self.say(cx, format!("Not shown: {}", what.join(", ")), true);
                            }
                            self.become_(doc, Some(path.clone()), l.format, l.lost, l.stamp);
                            self.remember(&path);
                        }
                        Err(e) => {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            self.say(cx, format!("{name}: {e}"), true);
                        }
                    }
                }
                Done::Chosen(p) => self.open(cx, p),
                Done::SaveTo(Some(p)) => self.save_to(cx, p, false),
                Done::SaveTo(None) => self.then = None,
                Done::Saved(path, version, Ok(stamp)) => {
                    self.busy = false;
                    self.saving = false;
                    self.doc.saved(version);
                    // What was not kept is gone now, or another file has it.
                    self.lost.clear();
                    self.stamp = stamp;
                    self.path = Some(path.clone());
                    self.remember(&path);
                    self.say(cx, "Saved", false);
                    // Asked for again meanwhile: that one, and then what was to follow.
                    if let Some((p, sure)) = self.again.take() {
                        self.save_to(cx, p, sure);
                        continue;
                    }
                    // Not when more was written meanwhile.
                    if let Some(t) = self.then.take().filter(|_| !self.doc.dirty()) {
                        self.go_on(cx, t);
                    }
                }
                Done::Changed(now) => {
                    self.busy = false;
                    self.saving = false;
                    self.again = None;
                    self.stamp = Some(now);
                    self.then = None;
                    let text =
                        "Not saved: another program changed this file. Save again to keep yours.";
                    self.say(cx, text, true);
                }
                Done::Saved(_, _, Err(e)) => {
                    self.busy = false;
                    self.saving = false;
                    self.again = None;
                    self.then = None;
                    self.say(cx, format!("Not saved: {e}"), true);
                }
                Done::Picture(Ok(p)) => {
                    self.busy = false;
                    self.doc.insert_picture(p);
                    self.moved(cx);
                }
                Done::Picture(Err(e)) => {
                    self.busy = false;
                    self.say(cx, e, true);
                }
            }
        }
        self.shown.take(cx.r);
        self.retitle(cx);
    }

    // --- Pictures ---

    /// Asks for a picture file, and puts it in.
    fn ask_picture(&mut self, cx: &Cx<'_>) {
        let owner = cx.win.map(|w| w.hwnd());
        let folder = crow_win32::files::known_folder(Known::Pictures).map(PathBuf::from);
        cx.work(&self.done.0, move || {
            let kinds = [
                (
                    "Pictures",
                    "*.png;*.jpg;*.jpeg;*.jfif;*.bmp;*.dib;*.gif;*.tif;*.tiff;*.ico;*.heic;*.webp",
                ),
                ("All files", "*.*"),
            ];
            let f = crow_win32::pick::open(owner, &kinds, folder.as_deref(), false);
            let path = f.into_iter().next()?;
            Some(Done::Picture(picture_file(&path)))
        });
    }

    /// Puts in a picture file (one that was dropped).
    fn put_picture(&mut self, cx: &Cx<'_>, path: PathBuf) {
        self.busy = true;
        cx.work(&self.done.0, move || {
            Some(Done::Picture(picture_file(&path)))
        });
    }

    /// The picture on the clipboard, put in; whether there was one.
    fn paste_picture(&mut self, cx: &Cx<'_>, win: crow_win32::window::Win) -> bool {
        let Some(dib) = crow_win32::clipboard::get_dib(win) else {
            return false;
        };
        self.busy = true;
        cx.work(&self.done.0, move || {
            let r = Renderer::new().map_err(|e| e.to_string());
            let p = r.and_then(|r| {
                // As large as a picture file may be; one that only says it is huge is refused.
                let px = r
                    .decode_dib_within(&dib, 16_384)
                    .map_err(|e| match e.message() {
                        m if m.is_empty() => "The picture on the clipboard can't be read".into(),
                        m => format!("The picture on the clipboard can't be pasted: {m}"),
                    })?;
                let png = r.encode_picture(&px, "png").map_err(|e| e.to_string())?;
                Picture::of(png, page::ROOM).ok_or_else(|| "The picture can't be read".into())
            });
            Some(Done::Picture(p))
        });
        true
    }

    /// The handle of the selected picture at a point: where the picture is, which corner, and
    /// the picture's place.
    fn handle_at(&self, x: f32, y: f32) -> Option<(Pos, usize, Rect)> {
        let (at, _) = self.doc.picture_selected()?;
        let r = self.page.picture_box(&self.doc, at)?;
        let near =
            |(hx, hy): (f32, f32)| (x - hx).abs() <= page::HANDLE && (y - hy).abs() <= page::HANDLE;
        let corner = page::corners(r).into_iter().position(near)?;
        Some((at, corner, r))
    }

    /// Where a picture would be with its corner taken to a point: as wide and high as goes
    /// with each other, the corner across from it where it was.
    fn resized(from: Rect, corner: usize, x: f32, y: f32) -> Rect {
        let (fx, fy) = page::corners(from)[(corner + 2) % 4];
        let k = ((x - fx).abs() / from.w.max(1.0))
            .max((y - fy).abs() / from.h.max(1.0))
            .max(8.0 / from.w.max(1.0).min(from.h.max(1.0)));
        let (w, h) = (from.w * k, from.h * k);
        let left = if corner == 0 || corner == 3 {
            fx - w
        } else {
            fx
        };
        let top = if corner < 2 { fy - h } else { fy };
        Rect::new(left, top, w, h)
    }

    // --- Editing ---

    /// After the text or the caret changed.
    fn moved(&mut self, cx: &mut Cx<'_>) {
        self.page.settle(cx.r, &self.doc);
        self.page.reveal(&self.doc);
        self.goal = None;
        self.wake(cx);
        self.retitle(cx);
    }

    fn wake(&mut self, cx: &Cx<'_>) {
        self.caret_on = true;
        self.blink = 0;
        if self.focused {
            cx.timer(T_BLINK, BLINK_MS);
        }
    }

    fn copy(&mut self, cx: &mut Cx<'_>) -> bool {
        if !self.doc.selected() {
            return false;
        }
        let Some(win) = cx.win else { return false };
        let sel = self.doc.selection();
        let text = self.doc.text(sel).replace(picture::OBJECT_STR, "");
        let rtf = rtf::write(&self.doc.parts(sel));
        // A picture by itself goes also as one, for Paint and the like.
        let dib = self.doc.picture_selected().and_then(|(_, p)| {
            let px = self.shown.pixels(p)?;
            let data = crow_render::on_white(&px.data);
            let (width, height) = (px.width, px.height);
            let bgra = crow_win32::shell::Bgra {
                width,
                height,
                data,
            };
            Some(crow_win32::capture::to_dib(&bgra))
        });
        let ok = match dib {
            Some(dib) => crow_win32::clipboard::set_rich_picture(win, &text, &rtf, &dib).is_ok(),
            None => crow_win32::clipboard::set_rich(win, &text, &rtf).is_ok(),
        };
        if !ok {
            self.say(cx, "The clipboard is in use by another program", true);
        }
        ok
    }

    fn paste(&mut self, cx: &mut Cx<'_>, plain: bool) {
        let Some(win) = cx.win else { return };
        if !plain
            && let Some(b) = crow_win32::clipboard::get_rich(win)
            && let Some(r) = rtf::read(&b)
            && r.paras.iter().any(|p| !p.text.is_empty())
        {
            self.doc.insert_paras(&r.paras);
            if !r.lost.is_empty() {
                self.say(cx, format!("Not pasted: {}", r.lost.join(", ")), false);
            }
        } else if !plain
            && crow_win32::clipboard::get_text(win).is_none_or(|t| t.trim().is_empty())
            && self.paste_picture(cx, win)
        {
            // A picture alone (a screenshot, Paint's): put in when it is read.
            return;
        } else if !plain
            && let Some(h) = crow_win32::clipboard::get_html(win)
            && let Some(paras) = html::read(&h, &self.doc.style())
        {
            self.doc.insert_paras(&paras);
        } else if let Some(t) = crow_win32::clipboard::get_text(win) {
            let t = t.replace("\r\n", "\n").replace('\r', "\n");
            self.doc.insert(&t, How::Other);
        }
        self.moved(cx);
    }

    /// A caret key.
    fn caret_key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        let d = &self.doc;
        let at = d.caret;
        let (a, b) = d.selection();
        self.page.settle(cx.r, d);
        let page = self.page.area.h - 60.0;
        let mut goal = None;
        let mut row = |down: bool, by: f32| {
            let c = self.page.caret(d, at);
            let x = self.goal.or(c.map(|c| c.x)).unwrap_or(0.0);
            goal = Some(x);
            self.page.row(d, at, x, down, by)
        };
        let to = match vk {
            k if k == VK_LEFT.0 && a != b && !shift && !ctrl => a,
            k if k == VK_RIGHT.0 && a != b && !shift && !ctrl => b,
            k if k == VK_LEFT.0 && ctrl => d.word(at, false),
            k if k == VK_RIGHT.0 && ctrl => d.word(at, true),
            k if k == VK_LEFT.0 => d.left(at),
            k if k == VK_RIGHT.0 => d.right(at),
            k if k == VK_UP.0 && ctrl => d.paragraph(at, false),
            k if k == VK_DOWN.0 && ctrl => d.paragraph(at, true),
            k if k == VK_UP.0 => row(false, 0.0),
            k if k == VK_DOWN.0 => row(true, 0.0),
            k if k == VK_PRIOR.0 => row(false, page),
            k if k == VK_NEXT.0 => row(true, page),
            k if k == VK_HOME.0 && ctrl => Pos::default(),
            k if k == VK_END.0 && ctrl => d.end(),
            k if k == VK_HOME.0 => self.page.row_ends(d, at).0,
            k if k == VK_END.0 => self.page.row_ends(d, at).1,
            _ => return false,
        };
        self.doc.go(to, shift);
        self.moved(cx);
        self.goal = goal;
        true
    }

    fn zoom(&mut self, cx: &Cx<'_>, z: f32) {
        self.page.zoom = (z * 20.0).round().clamp(8.0, 60.0) / 20.0;
        self.page.settle(cx.r, &self.doc);
        self.keep();
    }

    fn set_points(&mut self, half: u16) {
        let half = half.clamp(2, 800);
        self.doc.restyle(|s| s.size = half);
    }

    fn command(&mut self, cx: &mut Cx<'_>, c: usize) {
        match c {
            C_NEW => self.first_save(cx, Then::New),
            C_OPEN => self.first_save(cx, Then::Choose),
            C_SAVE => self.save(cx),
            C_SAVE_AS => self.ask_where(cx),
            C_PRINT => {
                if let Err(e) = print_page(&self.doc, &self.name()) {
                    eprintln!("print: {e}");
                }
                return;
            }
            C_EXIT => cx.close(),
            C_UNDO => self.doc.undo(),
            C_REDO => self.doc.redo(),
            C_COPY => {
                self.copy(cx);
                return;
            }
            C_CUT => {
                if self.copy(cx) {
                    self.doc.erase(self.doc.caret, How::Other);
                }
            }
            C_PASTE => return self.paste(cx, false),
            C_PASTE_TEXT => return self.paste(cx, true),
            C_DELETE => self.doc.erase(self.doc.caret, How::Other),
            C_ALL => {
                self.doc.select_all();
                return;
            }
            C_PICTURE => {
                self.ask_picture(cx);
                return;
            }
            C_PICTURE_SIZE => {
                if let Some((at, p)) = self.doc.picture_selected() {
                    let own = Picture {
                        scale: (100, 100),
                        ..(**p).clone()
                    };
                    self.doc.resize_picture(at, own);
                }
            }
            C_DATE => {
                let t = crow_win32::clock::now();
                let [time, date] =
                    [t.time_short(), t.date_short()].map(|v| String::from_utf16_lossy(&v));
                self.doc.insert(&format!("{time} {date}"), How::Other);
            }
            C_FIND | C_REPLACE => {
                let sel = self.doc.selection();
                let word = self.doc.text(sel);
                let mut f = Field::default();
                if sel.0.p == sel.1.p && word.len() < 100 {
                    f.set(&word);
                }
                self.find = Some(f);
                self.missing = false;
                self.in_with = false;
                if c == C_FIND {
                    self.with = None;
                } else if self.with.is_none() {
                    self.with = Some(Field::default());
                }
                return;
            }
            C_BOLD => {
                let on = !self.doc.style().bold;
                self.doc.restyle(|s| s.bold = on);
            }
            C_ITALIC => {
                let on = !self.doc.style().italic;
                self.doc.restyle(|s| s.italic = on);
            }
            C_UNDERLINE => {
                let on = !self.doc.style().underline;
                self.doc.restyle(|s| s.underline = on);
            }
            C_STRIKE => {
                let on = !self.doc.style().strike;
                self.doc.restyle(|s| s.strike = on);
            }
            C_BULLETS => self.doc.list(List::Bullet),
            C_NUMBERS => self.doc.list(List::Number),
            C_LESS => self
                .doc
                .restyle_paras(|l| l.indent = (l.indent - STEP).max(0)),
            C_MORE => self
                .doc
                .restyle_paras(|l| l.indent = (l.indent + STEP).min(10 * STEP)),
            C_COLOR | C_BACK => {
                let what = if c == C_COLOR {
                    Colors::Letters
                } else {
                    Colors::Behind
                };
                self.colors = if self.colors == what {
                    Colors::None
                } else {
                    what
                };
                self.color_key = None;
                return;
            }
            C_COLOR_KEYS => {
                self.colors = Colors::Letters;
                self.color_key = Some(self.color_now());
                return;
            }
            C_FONTS => return self.font_menu(cx),
            C_LARGER | C_SMALLER => {
                let now = self.doc.style().size;
                let all = POINT_SIZES.map(|p| p * 2);
                let to = if c == C_LARGER {
                    all.into_iter().find(|p| *p > now).unwrap_or(now + 20)
                } else {
                    let down = all.into_iter().rev().find(|p| *p < now);
                    down.unwrap_or(now.saturating_sub(2).max(2))
                };
                self.set_points(to);
            }
            c if c >= C_RECENT => {
                if let Some(p) = self.recent.get(c - C_RECENT).cloned() {
                    self.first_save(cx, Then::Open(p));
                }
                return;
            }
            c if c >= C_POINTS => {
                if let Some(p) = POINT_SIZES.get(c - C_POINTS) {
                    self.set_points(p * 2);
                }
            }
            c if c >= C_FONT => {
                if let Some(f) = self.fonts.get(c - C_FONT) {
                    let f: std::sync::Arc<str> = f.as_str().into();
                    self.doc.restyle(|s| s.font = f.clone());
                }
            }
            c if (C_SPACING..C_SPACING + SPACINGS.len()).contains(&c) => {
                let to = SPACINGS[c - C_SPACING];
                self.doc.restyle_paras(|l| l.spacing = to);
            }
            _ => return,
        }
        self.moved(cx);
    }

    fn seek(&mut self, cx: &mut Cx<'_>, back: bool) {
        let Some(f) = &self.find else { return };
        let (a, b) = self.doc.selection();
        let from = if back { a } else { b };
        match self.doc.find(&f.text, from, back) {
            Some((a, b)) => {
                self.doc.go(a, false);
                self.doc.go(b, true);
                self.missing = false;
                self.moved(cx);
            }
            None => self.missing = !f.text.is_empty(),
        }
    }

    /// Replaces what was found, if that is what is selected, and goes on to the next one.
    fn replace(&mut self, cx: &mut Cx<'_>) {
        let (Some(f), Some(w)) = (&self.find, &self.with) else {
            return;
        };
        if self.doc.is_at(&f.text) {
            self.doc.insert(&w.text, How::Other);
            self.moved(cx);
        }
        self.seek(cx, false);
    }

    fn replace_all(&mut self, cx: &mut Cx<'_>) {
        let (Some(f), Some(w)) = (&self.find, &self.with) else {
            return;
        };
        let n = self.doc.replace_all(&f.text, &w.text);
        self.missing = n == 0 && !f.text.is_empty();
        if n > 0 {
            let s = if n == 1 { "" } else { "es" };
            self.say(cx, format!("Replaced {n} match{s}"), false);
            self.moved(cx);
        }
    }

    /// The field that has the keyboard.
    fn field(&mut self) -> Option<&mut Field> {
        match self.in_with {
            true => self.with.as_mut(),
            false => self.find.as_mut(),
        }
    }

    // --- Drawing ---

    fn draw_title(&self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let file = Rect::new(8.0, 6.0, 66.0, 30.0);
        let c = ui.plate(file, 7.0, FILE, Kind::Flat(false));
        let g = Rect::new(file.x + 8.0, file.y, 18.0, file.h);
        ui.glyph('\u{E700}', &st.glyph, g, c);
        let t = Rect::new(file.x + 32.0, file.y, 30.0, file.h);
        ui.text("File", &st.body, t, c);
        let mut x = 80.0;
        for (id, glyph, on) in [
            (C_SAVE, '\u{E74E}', true),
            (C_UNDO, '\u{E7A7}', self.doc.can_undo()),
            (C_REDO, '\u{E7A6}', self.doc.can_redo()),
        ] {
            let r = Rect::new(x, 6.0, 32.0, 30.0);
            if on {
                ui.icon(r, glyph, (DO, id), Kind::Flat(false));
            } else {
                ui.glyph(glyph, &st.glyph, r, FAINT);
            }
            x += 34.0;
        }
        let name = if self.doc.dirty() {
            format!("• {}", self.name())
        } else {
            self.name()
        };
        let w = ui.size().0 - crow_ui::caption::WIDTH - x - 20.0;
        let t = Rect::new(x + 10.0, 6.0, w.max(0.0), 30.0);
        ui.text(&name, &st.body, t, MUTED);
    }

    fn draw_tools(&self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let style = self.doc.style();
        let look = self.doc.look();
        let y = TITLE_H + 5.0;
        let h = 33.0;
        let mut x = 10.0;
        let drop = |ui: &mut Ui<'_, '_>, x: f32, w: f32, id: Id, text: &str| {
            let r = Rect::new(x, y, w, h);
            let c = ui.plate(r, 7.0, id, Kind::Normal);
            let t = Rect::new(r.x + 10.0, r.y, r.w - 32.0, r.h);
            ui.text(text, &st.body, t, c);
            let g = Rect::new(r.right() - 24.0, r.y, 18.0, r.h);
            ui.glyph('\u{E70D}', &st.glyph_small, g, MUTED);
        };
        drop(ui, x, 168.0, FONT, &style.font);
        x += 174.0;
        let pts = if style.size.is_multiple_of(2) {
            format!("{}", style.size / 2)
        } else {
            format!("{}.5", style.size / 2)
        };
        drop(ui, x, 66.0, POINTS, &pts);
        x += 66.0;
        let gap = |ui: &mut Ui<'_, '_>, x: &mut f32| {
            let l = *x + 7.5;
            let color = Color::rgba(255, 255, 255, 0.08);
            ui.c.line((l, y + 4.0), (l, y + h - 4.0), color, 1.0);
            *x += 15.0;
        };
        gap(ui, &mut x);
        for (c, glyph, on) in [
            (C_BOLD, '\u{E8DD}', style.bold),
            (C_ITALIC, '\u{E8DB}', style.italic),
            (C_UNDERLINE, '\u{E8DC}', style.underline),
            (C_STRIKE, '\u{EDE0}', style.strike),
        ] {
            let r = Rect::new(x, y, h, h);
            ui.icon(r, glyph, (DO, c), Kind::Flat(on));
            x += 35.0;
        }
        for (c, glyph, color, on) in [
            (
                C_COLOR,
                '\u{E8D3}',
                style.color.map_or(TEXT, page::rgb),
                self.colors == Colors::Letters,
            ),
            (
                C_BACK,
                '\u{E7E6}',
                style.back.map_or(FAINT, page::rgb),
                self.colors == Colors::Behind,
            ),
        ] {
            let r = Rect::new(x, y, h, h);
            ui.icon(r, glyph, (DO, c), Kind::Flat(on));
            let bar = Rect::new(r.x + 8.0, r.bottom() - 6.0, r.w - 16.0, 3.0);
            ui.c.fill_round_rect(bar, 1.5, color);
            x += 35.0;
        }
        gap(ui, &mut x);
        for (i, a) in [Align::Left, Align::Center, Align::Right, Align::Justify]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(x, y, h, h);
            let c = ui.plate(r, 7.0, (ALIGN, i), Kind::Flat(look.align == a));
            for k in 0..4 {
                let w = if k % 2 == 0 || a == Align::Justify {
                    15.0
                } else {
                    9.0
                };
                let lx = r.x
                    + match a {
                        Align::Center => (r.w - w) / 2.0,
                        Align::Right => 24.0 - w,
                        _ => 9.0,
                    };
                let ly = r.y + 10.0 + k as f32 * 4.0;
                ui.c.fill_rect(Rect::new(lx, ly, w, 1.4), c);
            }
            x += 35.0;
        }
        gap(ui, &mut x);
        for (c, on) in [
            (C_BULLETS, look.list == List::Bullet),
            (C_NUMBERS, look.list == List::Number),
        ] {
            let r = Rect::new(x, y, h, h);
            if c == C_BULLETS {
                ui.icon(r, '\u{E8FD}', (DO, c), Kind::Flat(on));
            } else {
                let color = ui.plate(r, 7.0, (DO, c), Kind::Flat(on));
                for k in 0..3 {
                    let ly = r.y + 10.0 + k as f32 * 6.0;
                    ui.c.fill_rect(Rect::new(r.x + 15.0, ly, 10.0, 1.4), color);
                    let n = Rect::new(r.x + 6.0, ly - 4.0, 6.0, 9.0);
                    let digit = char::from(b'1' + k as u8).to_string();
                    ui.c.scaled((n.x, n.y), (0.6, 0.6), |c| {
                        let r = Rect::new(n.x, n.y, 10.0, 15.0);
                        c.text(&app::utf16(&digit), &st.small_c, r, color);
                    });
                }
            }
            x += 35.0;
        }
        for (c, left) in [(C_LESS, true), (C_MORE, false)] {
            let r = Rect::new(x, y, h, h);
            let color = ui.plate(r, 7.0, (DO, c), Kind::Flat(false));
            for k in 0..4 {
                let ly = r.y + 10.0 + k as f32 * 4.0;
                let (lx, w) = match k {
                    1 | 2 => (r.x + 16.0, 8.0),
                    _ => (r.x + 9.0, 15.0),
                };
                ui.c.fill_rect(Rect::new(lx, ly, w, 1.4), color);
            }
            let (m, t) = (r.y + r.h / 2.0, 2.6);
            let (p, q) = if left {
                (r.x + 9.0, r.x + 13.0)
            } else {
                (r.x + 13.0, r.x + 9.0)
            };
            ui.c.fill_polygon(&[(p, m), (q, m - t), (q, m + t)], color);
            x += 35.0;
        }
        gap(ui, &mut x);
        let r = Rect::new(x, y, h, h);
        ui.icon(r, '\u{EB9F}', (DO, C_PICTURE), Kind::Flat(false));
    }

    /// The colors to choose from.
    fn draw_colors(&self, ui: &mut Ui<'_, '_>) {
        if self.colors == Colors::None {
            return;
        }
        let st = ui.st;
        let letters = self.colors == Colors::Letters;
        let x = if letters { 405.0 } else { 440.0 };
        let r = Rect::new(x, TITLE_H + TOOLS_H, 10.0 * 27.0 + 21.0, 118.0);
        ui.c.shadow(r, 12.0, 6.0, 24.0, Color::rgba(0, 0, 0, 0.5));
        ui.c.fill_round_rect(r, 12.0, Color::rgba(38, 38, 44, 0.99));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, BORDER, 1.0);
        ui.hit(r, CARD);
        let b = Rect::new(r.x + 12.0, r.y + 12.0, r.w - 24.0, 32.0);
        let label = if letters { "Automatic" } else { "None" };
        let c = ui.plate(b, 7.0, (COLOR, COLORS.len()), Kind::Normal);
        ui.text(label, &st.body_c, b, c);
        for (i, color) in COLORS.into_iter().enumerate() {
            let at = Rect::new(
                r.x + 12.0 + (i % 10) as f32 * 27.0,
                r.y + 54.0 + (i / 10) as f32 * 28.0,
                23.0,
                23.0,
            );
            ui.c.fill_round_rect(at, 5.0, page::rgb(color));
            let a = if ui.hot((COLOR, i)) { 0.9 } else { 0.16 };
            let edge = Color::rgba(255, 255, 255, a);
            ui.c.stroke_round_rect(at.inset(0.5, 0.5), 4.5, edge, 1.0);
            ui.hit(at.inset(-2.0, -2.0), (COLOR, i));
            if self.color_key == Some(i) {
                crow_ui::stops::draw(ui.c, at);
            }
        }
        if self.color_key == Some(COLORS.len()) {
            crow_ui::stops::draw(ui.c, b);
        }
    }

    fn draw_find(&mut self, ui: &mut Ui<'_, '_>) {
        let Some(f) = &mut self.find else { return };
        let st = ui.st;
        let w = ui.size().0;
        let rh = if self.with.is_some() { 84.0 } else { 46.0 };
        let r = Rect::new(w - 402.0, TITLE_H + TOOLS_H + 10.0, 372.0, rh);
        ui.c.shadow(r, 10.0, 4.0, 18.0, Color::rgba(0, 0, 0, 0.45));
        ui.c.fill_round_rect(r, 10.0, Color::rgba(38, 38, 44, 0.99));
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        ui.hit(r, CARD);
        let at = Rect::new(r.x + 8.0, r.y + 7.0, 248.0, 32.0);
        f.draw(ui, at, FIND, !self.in_with, "Find");
        if self.missing {
            let t = Rect::new(at.right() - 78.0, at.y, 72.0, at.h);
            ui.text("Not found", &st.small_r, t, AMBER);
        }
        for (i, g) in ['\u{E70E}', '\u{E70D}', '\u{E711}'].into_iter().enumerate() {
            let b = Rect::new(r.x + 262.0 + i as f32 * 35.0, r.y + 7.0, 32.0, 32.0);
            ui.icon(b, g, (FIND_BTN, i), Kind::Flat(false));
        }
        if let Some(w) = &mut self.with {
            let y = r.y + 45.0;
            let mut x = r.right() - 8.0;
            for (i, label) in [(4, "All"), (3, "Replace")] {
                let bw = ui.button_w(label);
                x -= bw;
                let b = Rect::new(x, y, bw, 32.0);
                ui.button(b, label, (FIND_BTN, i), Kind::Normal);
                x -= 6.0;
            }
            let at = Rect::new(r.x + 8.0, y, x - r.x - 8.0, 32.0);
            w.draw(ui, at, WITH, self.in_with, "Replace with");
        }
    }

    fn draw_status(&self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let y = h - STATUS_H;
        let z = Rect::new(w - 72.0, y + 3.0, 60.0, STATUS_H - 6.0);
        let c = ui.plate(z, 6.0, ZOOM, Kind::Flat(false));
        ui.text(
            &format!("{:.0}%", self.page.zoom * 100.0),
            &st.small_c,
            z,
            c,
        );
        let t = Rect::new(16.0, y, w - 240.0, STATUS_H);
        match &self.note {
            Some((n, bad)) => {
                let color = if *bad { AMBER } else { ACCENT };
                ui.text(n, &st.small, t, color);
            }
            None => {
                let (words, chars) = self.doc.count();
                let s = |n: usize| if n == 1 { "" } else { "s" };
                let text = format!("{words} word{}, {chars} character{}", s(words), s(chars));
                ui.text(&text, &st.small, t, MUTED);
            }
        }
        let kind = match self.format {
            Format::Rtf => "Rich text",
            _ => "Text",
        };
        let k = Rect::new(w - 190.0, y, 108.0, STATUS_H);
        ui.text(kind, &st.small_r, k, MUTED);
    }

    // --- Input ---

    fn click(&mut self, cx: &mut Cx<'_>, id: Id) {
        match id {
            (DO, c) => self.command(cx, c),
            (ALIGN, i) => {
                let a = [Align::Left, Align::Center, Align::Right, Align::Justify][i];
                self.doc.restyle_paras(|l| l.align = a);
                self.moved(cx);
            }
            (COLOR, i) => {
                let c = COLORS.get(i).copied();
                match self.colors {
                    Colors::Letters => self.doc.restyle(|s| s.color = c),
                    _ => self.doc.restyle(|s| s.back = c),
                }
                self.colors = Colors::None;
                self.moved(cx);
            }
            (FIND_BTN, 0) => self.seek(cx, true),
            (FIND_BTN, 1) => self.seek(cx, false),
            (FIND_BTN, 3) => self.replace(cx),
            (FIND_BTN, 4) => self.replace_all(cx),
            (FIND_BTN, _) => self.find = None,
            ZOOM => self.zoom(cx, 1.0),
            (ASK, b) => match (self.ask.take(), b) {
                (Some(Ask::Unsaved(then)), 0) => {
                    self.then = Some(then);
                    self.save(cx);
                }
                (Some(Ask::Unsaved(then)), 1) => self.go_on(cx, then),
                (Some(Ask::Lossy(path, _)), 0) => {
                    self.told = true;
                    self.save_to(cx, path, true);
                }
                (Some(Ask::Lossy(..)), 1) => self.ask_where(cx),
                _ => self.then = None,
            },
            _ => {}
        }
    }

    fn file_menu(&self, cx: &mut Cx<'_>) {
        let mut v = vec![
            item(C_NEW, '\u{E710}', "New\tCtrl+N"),
            item(C_OPEN, '\u{E8E5}', "Open…\tCtrl+O"),
        ];
        if !self.recent.is_empty() {
            let all = self.recent.iter().enumerate();
            v.push(Entry::Sub {
                glyph: '\u{E823}',
                picture: None,
                label: "Recent".into(),
                entries: all
                    .map(|(i, p)| {
                        let n = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                        item(C_RECENT + i, '\u{E8A5}', &n)
                    })
                    .collect(),
            });
        }
        let spacing = self.doc.look().spacing;
        v.extend([
            Entry::Separator,
            item(C_SAVE, '\u{E74E}', "Save\tCtrl+S"),
            item(C_SAVE_AS, '\u{E792}', "Save as…\tCtrl+Shift+S"),
            item(C_PRINT, '\u{E749}', "Print…\tCtrl+P"),
            Entry::Separator,
            item(C_FIND, '\u{E721}', "Find\tCtrl+F"),
            item(C_REPLACE, '\u{E8AB}', "Replace\tCtrl+H"),
            item(C_DATE, '\u{E787}', "Time and date\tF5"),
            item(C_PICTURE, '\u{EB9F}', "Picture…"),
            Entry::Sub {
                glyph: '\u{E8FD}',
                picture: None,
                label: "Space between lines".into(),
                entries: SPACINGS
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let label = format!("{}.{:02}", s / 100, s % 100);
                        choice(C_SPACING + i, &label, *s == spacing)
                    })
                    .collect(),
            },
            Entry::Separator,
            item(C_EXIT, '\u{E7E8}', "Exit"),
        ]);
        cx.menu(v, (8.0, TITLE_H - 2.0));
    }

    /// The fonts to choose from, under their box.
    fn font_menu(&self, cx: &mut Cx<'_>) {
        let now = self.doc.style().font;
        let all = self.fonts.iter().enumerate();
        let v = all
            .map(|(i, f)| choice(C_FONT + i, f, **f == *now))
            .collect();
        cx.menu(v, (10.0, TITLE_H + TOOLS_H - 4.0));
    }

    /// Where the keyboard begins on the color card: the color there is now.
    fn color_now(&self) -> usize {
        let style = self.doc.style();
        let now = match self.colors {
            Colors::Behind => style.back,
            _ => style.color,
        };
        now.and_then(|c| COLORS.iter().position(|k| *k == c))
            .unwrap_or(COLORS.len())
    }

    /// A key while the color card is open: whether it was one of the card's.
    fn color_card_key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let at = self.color_key;
        match vk {
            k if k == VK_ESCAPE.0 => self.colors = Colors::None,
            k if k == VK_TAB.0 && at.is_some() => {
                // The color behind the letters, or of them again.
                self.colors = match self.colors {
                    Colors::Letters => Colors::Behind,
                    _ => Colors::Letters,
                };
                self.color_key = Some(self.color_now());
            }
            k if [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0].contains(&k) => {
                let from = at.unwrap_or_else(|| self.color_now());
                self.color_key = Some(color_step(from, k));
            }
            0x0D | 0x20 => {
                let Some(i) = at else { return false };
                self.ate_space = vk == 0x20;
                self.click(cx, (COLOR, i));
            }
            _ => return false,
        }
        true
    }

    /// The menu of the text.
    fn edit_menu(&self, cx: &mut Cx<'_>, at: (f32, f32)) {
        let sel = self.doc.selected();
        let maybe = |id, glyph, label: &str| Entry::Rich {
            id,
            glyph,
            picture: None,
            label: label.into(),
            checked: false,
            enabled: sel,
        };
        let mut v = vec![
            maybe(C_CUT, '\u{E8C6}', "Cut\tCtrl+X"),
            maybe(C_COPY, '\u{E8C8}', "Copy\tCtrl+C"),
            item(C_PASTE, '\u{E77F}', "Paste\tCtrl+V"),
            item(
                C_PASTE_TEXT,
                '\u{E8D2}',
                "Paste only the text\tCtrl+Shift+V",
            ),
            maybe(C_DELETE, '\u{E74D}', "Delete\tDel"),
            Entry::Separator,
            item(C_ALL, '\u{E8B3}', "Select all\tCtrl+A"),
            item(C_PICTURE, '\u{EB9F}', "Insert a picture…"),
            Entry::Separator,
            item(C_FONTS, '\u{E8D2}', "Font\tCtrl+Shift+F"),
            item(
                C_COLOR_KEYS,
                '\u{E8D3}',
                "Color of the letters\tCtrl+Shift+K",
            ),
        ];
        if let Some((_, p)) = self.doc.picture_selected() {
            v.push(Entry::Rich {
                id: C_PICTURE_SIZE,
                glyph: '\u{E740}',
                picture: None,
                label: "Picture at its own size".into(),
                checked: false,
                enabled: p.scale != (100, 100),
            });
        }
        cx.menu(v, at);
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
        if !matches!(id, CARD | (COLOR, _)) && id != (DO, C_COLOR) && id != (DO, C_BACK) {
            self.colors = Colors::None;
        }
        match (id, button) {
            (FILE, _) => self.file_menu(cx),
            (FONT, _) => self.font_menu(cx),
            (POINTS, _) => {
                let now = self.doc.style().size;
                let all = POINT_SIZES.iter().enumerate();
                let v = all
                    .map(|(i, p)| choice(C_POINTS + i, &p.to_string(), p * 2 == now))
                    .collect();
                cx.menu(v, (184.0, TITLE_H + TOOLS_H - 4.0));
            }
            (PAPER, Button::Right) => {
                let at = self.page.at(&self.doc, x, y);
                let (a, b) = self.doc.selection();
                match self.page.picture_at(&self.doc, x, y) {
                    // The picture's menu is for it.
                    Some(p) if !(a <= p && p < b) => {
                        self.doc.go(p, false);
                        self.doc.go(self.doc.right(p), true);
                    }
                    Some(_) => {}
                    None if !(a <= at && at < b) => self.doc.go(at, false),
                    None => {}
                }
                self.edit_menu(cx, (x, y));
            }
            (PAPER, Button::Left) => {
                self.find = self.find.take().filter(|f| !f.text.is_empty());
                if let Some((at, corner, from)) = self.handle_at(x, y) {
                    let to = from;
                    self.drag = Drag::Resize {
                        at,
                        corner,
                        from,
                        to,
                    };
                    return true;
                }
                // A click on a picture selects it.
                let picture = self.page.picture_at(&self.doc, x, y);
                if let Some(at) = picture.filter(|_| !cx.mods.shift && clicks < 3) {
                    self.doc.go(at, false);
                    self.doc.go(self.doc.right(at), true);
                    self.drag = Drag::None;
                    self.goal = None;
                    return true;
                }
                let at = self.page.at(&self.doc, x, y);
                if cx.mods.shift && clicks == 1 {
                    self.doc.go(at, true);
                    let a = self.doc.anchor;
                    self.drag = Drag::Select(a, a);
                } else {
                    let (a, b) = match clicks {
                        1 => (at, at),
                        2 => self.doc.word_at(at),
                        _ => (
                            Pos::new(at.p, 0),
                            Pos::new(at.p, self.doc.paras[at.p].text.len()),
                        ),
                    };
                    self.doc.go(a, false);
                    self.doc.go(b, true);
                    self.drag = Drag::Select(a, b);
                }
                self.goal = None;
                self.wake(cx);
            }
            (SCROLL, Button::Left) => {
                let t = self.thumb;
                let on = y >= t.y && y < t.bottom();
                let grip = if on { y - t.y } else { t.h / 2.0 };
                self.drag = Drag::Scroll(grip);
                self.scroll_bar(y);
            }
            (FIND | WITH, _) => {
                self.drag = Drag::Field;
                self.in_with = id == WITH;
                if let Some(f) = self.field() {
                    f.press(x, clicks, cx);
                }
            }
            _ => return false,
        }
        true
    }

    fn scroll_bar(&mut self, y: f32) {
        let Drag::Scroll(grip) = self.drag else {
            return;
        };
        let a = self.page.area;
        let room = a.h - self.thumb.h;
        if room > 0.0 {
            self.page.scroll_to((y - grip - a.y) / room);
        }
    }

    fn select_to(&mut self, x: f32, y: f32) {
        let Drag::Select(a, b) = self.drag else {
            return;
        };
        let at = self.page.at(&self.doc, x, y);
        let words = a != b;
        let (from, to) = if at < a {
            let to = if words { self.doc.word_at(at).0 } else { at };
            (b, to)
        } else {
            let to = if words { self.doc.word_at(at).1 } else { at };
            (a, to.max(b))
        };
        self.doc.go(from, false);
        self.doc.go(to, true);
    }

    fn key(&mut self, cx: &mut Cx<'_>, vk: u16) -> bool {
        let (ctrl, shift, alt) = (cx.mods.ctrl, cx.mods.shift, cx.mods.alt);
        if let Some(a) = &self.ask {
            let sure = matches!(a, Ask::Unsaved(_));
            match vk {
                k if k == VK_ESCAPE.0 => self.click(cx, (ASK, 2)),
                k if k == VK_RETURN.0 && sure => self.click(cx, (ASK, 0)),
                _ => return false,
            }
            return true;
        }
        if alt {
            // Alt+F: the File menu, as in WordPad.
            if vk == 0x46 && !ctrl && !shift {
                self.file_menu(cx);
                return true;
            }
            return false;
        }
        let letter = vk as u8 as char;
        if ctrl {
            let c = match (letter, shift) {
                ('N', _) => C_NEW,
                ('O', _) => C_OPEN,
                ('S', false) => C_SAVE,
                ('S', true) => C_SAVE_AS,
                ('F', false) => C_FIND,
                ('F', true) => C_FONTS,
                ('K', true) => C_COLOR_KEYS,
                ('H', _) => C_REPLACE,
                ('P', _) => C_PRINT,
                ('Z', false) if self.find.is_none() => C_UNDO,
                ('Z', true) | ('Y', _) if self.find.is_none() => C_REDO,
                ('X', _) if self.find.is_none() => C_CUT,
                ('C', _) if self.find.is_none() => C_COPY,
                ('V', false) if self.find.is_none() => C_PASTE,
                ('V', true) if self.find.is_none() => C_PASTE_TEXT,
                ('A', _) if self.find.is_none() => C_ALL,
                ('B', _) => C_BOLD,
                ('I', _) => C_ITALIC,
                ('U', _) => C_UNDERLINE,
                ('L', true) => C_BULLETS,
                _ => 0,
            };
            if c != 0 {
                self.command(cx, c);
                return true;
            }
            let align = match letter {
                'L' => Some(0),
                'E' => Some(1),
                'R' => Some(2),
                'J' => Some(3),
                _ => None,
            };
            if let Some(i) = align {
                self.click(cx, (ALIGN, i));
                return true;
            }
            match vk {
                0xBE if shift => self.command(cx, C_LARGER),
                0xBC if shift => self.command(cx, C_SMALLER),
                0xBB | 0x6B => self.zoom(cx, self.page.zoom + 0.1),
                0xBD | 0x6D => self.zoom(cx, self.page.zoom - 0.1),
                0x30 | 0x60 => self.zoom(cx, 1.0),
                _ => {}
            }
        }
        if self.colors != Colors::None && !ctrl && self.color_card_key(cx, vk) {
            return true;
        }
        // Cut, copy and paste, as they were before Ctrl+X, C and V, and still are.
        let old = match vk {
            0x7B => Some(C_SAVE_AS), // F12
            _ if self.find.is_some() => None,
            k if k == VK_INSERT.0 && ctrl && !shift => Some(C_COPY),
            k if k == VK_INSERT.0 && shift && !ctrl => Some(C_PASTE),
            k if k == VK_DELETE.0 && shift && !ctrl => Some(C_CUT),
            k if k == VK_F5.0 => Some(C_DATE),
            _ => None,
        };
        if let Some(c) = old {
            self.command(cx, c);
            return true;
        }
        if vk == 0x5D || vk == 0x79 && shift {
            // The menu key, or Shift+F10.
            let a = self.page.area;
            let c = self.page.caret(&self.doc, self.doc.caret);
            let at = c.map_or((a.x + 40.0, a.y + 40.0), |c| (c.x, c.bottom()));
            self.edit_menu(cx, at);
            return true;
        }
        if vk == 0x72 {
            // F3
            if self.find.is_none() {
                self.command(cx, C_FIND);
            }
            self.seek(cx, shift);
            return true;
        }
        if self.find.is_some() {
            match vk {
                k if k == VK_ESCAPE.0 => self.find = None,
                k if k == VK_RETURN.0 && self.in_with => self.replace(cx),
                k if k == VK_RETURN.0 => self.seek(cx, shift),
                k if k == VK_TAB.0 => {
                    self.in_with = !self.in_with && self.with.is_some();
                    if let Some(f) = self.field() {
                        f.select_all();
                    }
                }
                k => return self.field().is_some_and(|f| f.key(k, cx)),
            }
            return true;
        }
        if self.caret_key(cx, vk) {
            return true;
        }
        match vk {
            k if k == VK_ESCAPE.0 => {
                self.colors = Colors::None;
                return true;
            }
            k if k == VK_RETURN.0 => self.doc.enter(),
            k if k == VK_TAB.0 && !ctrl => {
                let (a, b) = self.doc.selection();
                let p = &self.doc.paras[a.p];
                if a.p != b.p || a.o == 0 && p.look.list != List::None {
                    self.command(cx, if shift { C_LESS } else { C_MORE });
                } else if !shift {
                    self.doc.insert("\t", How::Type);
                }
            }
            k if k == VK_BACK.0 => {
                let at = self.doc.caret;
                let look = self.doc.paras[at.p].look;
                if !self.doc.selected() && at.o == 0 && (look.list != List::None || look.indent > 0)
                {
                    // Out of the list first.
                    match look.list {
                        List::None => self.doc.restyle_paras(|l| l.indent = 0),
                        l => self.doc.list(l),
                    }
                } else {
                    let to = if ctrl {
                        self.doc.word(at, false)
                    } else {
                        self.doc.left(at)
                    };
                    self.doc.erase(to, How::Erase);
                }
            }
            k if k == VK_DELETE.0 => {
                let at = self.doc.caret;
                let to = if ctrl {
                    self.doc.word(at, true)
                } else {
                    self.doc.right(at)
                };
                self.doc.erase(to, How::Erase);
            }
            _ => return false,
        }
        self.moved(cx);
        true
    }

    fn char(&mut self, cx: &mut Cx<'_>, c: char) {
        if self.ask.is_some() || std::mem::take(&mut self.ate_space) && c == ' ' {
            return;
        }
        if self.find.is_some() {
            if let Some(f) = self.field() {
                f.char(c, cx.win);
            }
            return;
        }
        if c.is_control() {
            return;
        }
        if let (Some(win), Some(at)) = (cx.win, self.page.caret(&self.doc, self.doc.caret)) {
            let d = win.dpi();
            crow_win32::ime::place(win, dpi::to_px(at.x, d), dpi::to_px(at.y, d));
        }
        self.doc.insert(c.encode_utf8(&mut [0; 4]), How::Type);
        // A list that is begun by typing "- " or "1. ".
        if c == ' ' {
            self.begin_list();
        }
        self.moved(cx);
    }

    fn begin_list(&mut self) {
        let at = self.doc.caret;
        let p = &self.doc.paras[at.p];
        if p.look.list != List::None {
            return;
        }
        let kind = match &p.text[..at.o] {
            "- " | "* " => List::Bullet,
            "1. " | "1) " => List::Number,
            _ => return,
        };
        self.doc.erase(Pos::new(at.p, 0), How::Other);
        self.doc.list(kind);
    }
}

impl App for Write {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let (w, h) = ui.size();
        let top = TITLE_H + TOOLS_H;
        let area = Rect::new(0.0, top, w, (h - top - STATUS_H).max(40.0));
        ui.c.fill_round_rect_on_base(area, 0.0, Color::rgba(0, 0, 0, 0.22));
        self.page.area = area;
        ui.hit(area, PAPER);
        let caret = self.focused && self.caret_on && self.find.is_none() && self.ask.is_none();
        self.page.draw(ui, &self.doc, caret, &self.shown);
        self.shown.start();
        if let Drag::Resize { to, .. } = self.drag {
            ui.clip(area, |ui| {
                let line = Color::rgba(40, 40, 46, 0.9);
                ui.c.stroke_round_rect(to.inset(0.5, 0.5), 0.0, line, 1.0);
            });
        }
        let (at, shown) = self.page.bar();
        self.thumb = ui.scrollbar(
            Rect::new(area.x, area.y, area.w - 2.0, area.h),
            at,
            shown,
            SCROLL,
        );
        self.draw_title(ui);
        self.draw_tools(ui);
        self.draw_status(ui);
        self.draw_find(ui);
        self.draw_colors(ui);
        match &self.ask {
            None => {}
            Some(Ask::Unsaved(_)) => ui.ask(
                &format!("Save \"{}\"?", self.name()),
                "It has changes that are not saved.",
                &[
                    ("Cancel", (ASK, 2), Kind::Normal),
                    ("Don't save", (ASK, 1), Kind::Normal),
                    ("Save", (ASK, 0), Kind::Primary),
                ],
            ),
            Some(Ask::Lossy(_, text)) => ui.ask(
                "Something would be lost",
                text,
                &[
                    ("Cancel", (ASK, 2), Kind::Normal),
                    ("Save it all the same", (ASK, 0), Kind::Danger),
                    ("Save as…", (ASK, 1), Kind::Primary),
                ],
            ),
        }
    }

    fn cursor(&self, x: f32, y: f32, over: Option<Id>) -> Cursor {
        let corner = match self.drag {
            Drag::Resize { corner, .. } => Some(corner),
            Drag::None if over == Some(PAPER) => self.handle_at(x, y).map(|h| h.1),
            _ => None,
        };
        match over {
            _ if corner.is_some() => match corner {
                Some(0 | 2) => Cursor::Falling,
                _ => Cursor::Rising,
            },
            _ if matches!(self.drag, Drag::Select(..)) => Cursor::Text,
            Some(PAPER) if self.page.picture_at(&self.doc, x, y).is_some() => Cursor::Arrow,
            Some(PAPER | FIND | WITH) => Cursor::Text,
            _ => Cursor::Arrow,
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Start => {
                let tell = cx
                    .win
                    .map(|w| -> shown::Tell { Arc::new(move || w.post(app::READY, 0, 0)) });
                self.shown = Shown::new(tell);
                self.draft = self
                    .dir
                    .as_deref()
                    .and_then(|d| crow_ui::draft::Draft::new(d, "rtf"));
                if let Some(p) = self.opening.take() {
                    self.open(cx, p);
                } else if let Some(p) = self.draft.as_ref().and_then(file::take_unsaved) {
                    // Windows went off before it was saved.
                    let mut d = Doc::of(p);
                    d.saved(u64::MAX);
                    self.drafted = Some(d.version());
                    self.doc = d;
                }
                self.retitle(cx);
                self.wake(cx);
            }
            Ev::Ready => self.ready(cx),
            Ev::Picked(c) => self.command(cx, c),
            Ev::Dropped(files) => {
                // One far away is not looked at here: a share that is gone keeps whoever looks
                // waiting. Reading it says.
                let near = |p: &PathBuf| crow_win32::files::is_on_fixed_drive(&p.to_string_lossy());
                if let Some(p) = files.into_iter().find(|p| !near(p) || p.is_file()) {
                    // A picture goes into the text, as in WordPad.
                    if is_picture(&p) {
                        self.put_picture(cx, p);
                    } else {
                        self.first_save(cx, Then::Open(p));
                    }
                }
            }
            Ev::Focus(on) => {
                self.focused = on;
                if on {
                    self.wake(cx);
                } else {
                    cx.stop(T_BLINK);
                }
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
            Ev::Timer(T_KEEP) => {
                self.keep_draft(cx, false);
                return false;
            }
            Ev::Timer(T_DRAG) => {
                let a = self.page.area;
                let (x, y) = cx.at;
                let out = (y - a.bottom()).max(0.0) - (a.y - y).max(0.0);
                if out == 0.0 || !matches!(self.drag, Drag::Select(..)) {
                    cx.stop(T_DRAG);
                } else {
                    self.page.scroll += out.signum() * (out.abs() * 0.6).clamp(6.0, 200.0);
                    self.page.settle(cx.r, &self.doc);
                    self.select_to(x, y.clamp(a.y, a.bottom() - 1.0));
                }
            }
            Ev::Down {
                x,
                y,
                id,
                button,
                clicks,
            } => return self.down(cx, (x, y), id, button, clicks),
            Ev::Move { x, y } => match self.drag {
                Drag::None => return false,
                Drag::Select(..) => {
                    let a = self.page.area;
                    if y < a.y || y > a.bottom() {
                        cx.timer(T_DRAG, 30);
                    } else {
                        self.select_to(x, y);
                    }
                }
                Drag::Scroll(_) => self.scroll_bar(y),
                Drag::Field => return self.field().is_some_and(|f| f.moved(x, cx)),
                Drag::Resize {
                    at,
                    corner,
                    from,
                    to: _,
                } => {
                    let to = Self::resized(from, corner, x, y);
                    self.drag = Drag::Resize {
                        at,
                        corner,
                        from,
                        to,
                    };
                }
            },
            Ev::Up { .. } | Ev::Leave => {
                cx.stop(T_DRAG);
                if let Some(f) = self.field() {
                    f.release();
                }
                let drag = std::mem::replace(&mut self.drag, Drag::None);
                if let Drag::Resize { at, from, to, .. } = drag
                    && to != from
                    && let Some(p) = self.doc.picture_at(at)
                {
                    // In twips, as it is on the page.
                    let w = (to.w / self.page.zoom * 15.0).round() as i32;
                    let p = p.width(w);
                    self.doc.resize_picture(at, p);
                    self.moved(cx);
                }
                if drag == Drag::None {
                    return false;
                }
            }
            Ev::Click(id) => self.click(cx, id),
            Ev::Wheel { notches, .. } => {
                if cx.mods.ctrl {
                    self.zoom(cx, self.page.zoom + notches * 0.1);
                } else {
                    self.page.scroll -= crow_win32::wheel::by(notches, 90.0, cx.size.1 - 180.0);
                    self.page.settle(cx.r, &self.doc);
                }
            }
            Ev::Key(vk) => return self.key(cx, vk),
            Ev::Char(c) => self.char(cx, c),
            Ev::Close => {
                if self.closed || !self.doc.dirty() {
                    self.closed = true;
                    return false;
                }
                self.ask = Some(Ask::Unsaved(Then::Close));
            }
            Ev::End => {
                // Twice, when Windows goes.
                if self.closed {
                    if self.drafted.take().is_some() {
                        self.forget();
                    }
                } else {
                    self.keep_draft(cx, true);
                    self.drafted = None;
                }
                self.closed = true;
                return false;
            }
            _ => return false,
        }
        true
    }
}

/// Whether a file is a picture, to go into the text, by its name.
fn is_picture(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    let known = [
        "png", "jpg", "jpeg", "jfif", "jpe", "bmp", "dib", "gif", "tif", "tiff", "ico", "heic",
        "webp",
    ];
    ext.is_some_and(|e| known.contains(&e.as_str()))
}

/// The largest picture file that is put in.
const MOST_PICTURE: u64 = 100 << 20;

/// A picture file as it goes into the text: PNG and JPEG as they are, others as PNG. (On a
/// worker.)
fn picture_file(path: &Path) -> Result<Picture, String> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let meta = std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if meta.len() > MOST_PICTURE {
        return Err(format!("{name} is too large for Write"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    picture_bytes(bytes).ok_or_else(|| format!("{name} is no picture Write can read"))
}

fn picture_bytes(bytes: Vec<u8>) -> Option<Picture> {
    if picture::measure(&bytes).is_some() {
        return Picture::of(bytes, page::ROOM);
    }
    let r = Renderer::new().ok()?;
    let px = r.decode_bytes(&bytes, 16_384).ok()?;
    let png = r.encode_picture(&px, "png").ok()?;
    Picture::of(png, page::ROOM)
}

/// A picture to look at: a sky, a sun and hills.
fn landscape(w: u32, h: u32) -> crow_render::Pixels {
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let hill = 0.62 + 0.12 * (fx * 7.0).sin() * (fx * 2.3 + 0.5).cos();
            let sun = ((fx - 0.72).powi(2) + (fy * h as f32 / w as f32 - 0.18).powi(2)).sqrt();
            let [r, g, b] = if fy > hill {
                let k = 1.0 - (fy - hill) * 1.4;
                [60.0 * k, 140.0 * k + 30.0, 70.0 * k]
            } else if sun < 0.07 {
                [255.0, 214.0, 90.0]
            } else {
                [120.0 + 100.0 * fy, 170.0 + 60.0 * fy, 235.0]
            };
            data.extend([b as u8, g as u8, r as u8, 255]);
        }
    }
    crow_render::Pixels {
        width: w,
        height: h,
        data,
    }
}

/// Something to look at.
fn demo(d: &mut app::Driver<'_, Write>) {
    let w = &mut *d.app;
    w.doc.restyle(|s| {
        s.size = 48;
        s.bold = true;
    });
    w.doc.restyle_paras(|l| l.align = Align::Center);
    w.doc.insert("A letter", How::Type);
    w.doc.enter();
    w.doc.restyle(|s| *s = model::Style::default());
    w.doc.restyle_paras(|l| {
        l.align = Align::Justify;
        l.after = 160;
        l.spacing = 115;
    });
    w.doc.insert(
        "Dear crow, this is what the new program is for: short letters and notes, with \
         fonts and colors where they are wanted, kept in files that every other program \
         can open. Some of it is ",
        How::Type,
    );
    w.doc.restyle(|s| s.bold = true);
    w.doc.insert("bold", How::Type);
    w.doc.restyle(|s| s.bold = false);
    w.doc.insert(", some ", How::Type);
    w.doc.restyle(|s| {
        s.italic = true;
        s.color = Some([192, 0, 0]);
    });
    w.doc.insert("slanted and red", How::Type);
    w.doc.restyle(|s| {
        s.italic = false;
        s.color = None;
        s.back = Some([255, 255, 0]);
        s.underline = true;
    });
    w.doc.insert("marked", How::Type);
    w.doc.restyle(|s| {
        s.back = None;
        s.underline = false;
        s.font = "Comic Sans MS".into();
    });
    w.doc.insert(" or in another font.", How::Type);
    w.doc.enter();
    w.doc.restyle(|s| *s = model::Style::default());
    w.doc.list(List::Bullet);
    w.doc.insert("the first thing", How::Type);
    w.doc.enter();
    w.doc.insert("and the second", How::Type);
    w.doc.enter();
    w.doc.list(List::Number);
    w.doc.insert("then one that counts", How::Type);
    w.doc.enter();
    w.doc.insert("up to two", How::Type);
    w.doc.enter();
    w.doc.enter();
    w.doc.insert("The end, and a picture: ", How::Type);
    if let Ok(r) = Renderer::new()
        && let Ok(png) = r.encode_picture(&landscape(320, 180), "png")
        && let Some(p) = Picture::of(png, page::ROOM)
    {
        w.doc.insert_picture(p);
    }
    w.doc.go(Pos::new(1, 20), false);
    w.doc.go(Pos::new(1, 130), true);
}

fn snapshot(out: &str, path: Option<&String>) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let mut w = Write::new(&r, None, path.map(PathBuf::from));
    app::snapshot(out, SIZE, &r, &mut w, |d| {
        d.tell(Ev::Start);
        let _ = d.draw();
        match std::env::var("CROWSHELL_SNAPSHOT_DEMO").as_deref() {
            Ok("colors") => {
                demo(d);
                d.tell(Ev::Picked(C_COLOR));
            }
            Ok("color-keys") => {
                // Ctrl+Shift+K, then Down and Right twice: the keyboard on the third color.
                demo(d);
                d.tell(Ev::Picked(C_COLOR_KEYS));
                for k in [VK_DOWN.0, VK_RIGHT.0, VK_RIGHT.0] {
                    d.tell(Ev::Key(k));
                }
            }
            Ok(what @ ("find" | "replace")) => {
                demo(d);
                d.tell(Ev::Picked(if what == "find" { C_FIND } else { C_REPLACE }));
                d.type_text("second");
                d.tell(Ev::Key(VK_RETURN.0));
            }
            Ok("ask") => {
                demo(d);
                d.tell(Ev::Close);
            }
            Ok("picture") => {
                demo(d);
                let doc = &mut d.app.doc;
                let first = doc.pictures().next().map(|(at, _)| at);
                if let Some(at) = first {
                    let end = doc.right(at);
                    doc.go(at, false);
                    doc.go(end, true);
                    d.app.page.scroll = 1.0e6;
                }
            }
            Ok(_) => demo(d),
            Err(_) => {}
        }
    })
}

/// Opens the print page for a document, in a process of its own.
fn print_page(d: &Doc, name: &str) -> crow_win32::Result<()> {
    let path = crow_ui::print::temporary("rtf");
    std::fs::write(&path, rtf::write(&d.paras))?;
    let (file, name) = (path.display(), name.replace('"', "'"));
    let args = format!("--print \"{file}\" --name \"{name}\"");
    crow_ui::print::start("crowshell-write.exe", &args)
}

/// What that process does: `--print file.rtf [--name <what it is called>]`.
fn print(args: &[String], shot: Option<&str>) -> crow_win32::Result<()> {
    let Some(path) = args.first().map(PathBuf::from) else {
        return Ok(());
    };
    let bytes = std::fs::read(&path)?;
    let stem = path.file_name().unwrap_or_default().to_string_lossy();
    // Only what was made to be printed goes away.
    if path.parent() == Some(&*std::env::temp_dir()) && stem.starts_with("crowshell-print-") {
        let _ = std::fs::remove_file(&path);
    }
    let name = match args.iter().position(|a| a == "--name") {
        Some(i) => args.get(i + 1).cloned().unwrap_or_default(),
        None => stem.into_owned(),
    };
    let Some(read) = rtf::read(&bytes) else {
        eprintln!("{} is no formatted text (.rtf)", path.display());
        return Ok(());
    };
    let doc = std::sync::Arc::new(sheets::Sheets {
        name,
        paras: read.paras,
    });
    let r = Renderer::new()?;
    match shot {
        Some(out) => crow_ui::print::snapshot(doc, &r, out, false),
        None => crow_ui::print::run(doc, r),
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    if args.first().is_some_and(|a| a == "--print") {
        let _ = crow_ui::glass::load();
        return match print(&args[1..], shot.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("fatal: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let result = match shot {
        Some(out) => snapshot(&out, args.first()),
        None => (|| {
            let r = Renderer::new()?;
            let w = Write::new(&r, file::folder(), args.first().map(PathBuf::from));
            let o = app::Options {
                class: CLASS,
                title: "Write".into(),
                size: SIZE,
                min: (850.0, 420.0),
                caption: TITLE_H,
                backend: Backend::Software,
            };
            app::run(o, r, w)
        })(),
    };
    // A save that was asked for is written to its end, also after the window was closed.
    while crow_ui::doing::any() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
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
    use super::*;

    fn with(f: impl FnOnce(&mut app::Driver<'_, Write>)) {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut w = Write::new(&r, None, None);
        let out =
            std::env::temp_dir().join(format!("crow-write-{:?}.png", std::thread::current().id()));
        app::snapshot(&out.to_string_lossy(), SIZE, &r, &mut w, f).unwrap();
        let _ = std::fs::remove_file(out);
    }

    fn all(d: &app::Driver<'_, Write>) -> String {
        let doc = &d.app.doc;
        doc.text((Pos::default(), doc.end())).replace("\r\n", "|")
    }

    fn ctrl(d: &mut app::Driver<'_, Write>, vk: u16) {
        d.mods.ctrl = true;
        d.tell(Ev::Key(vk));
        d.mods.ctrl = false;
    }

    #[test]
    fn used_like_a_user_would() {
        with(|d| {
            d.type_text("one two");
            d.tell(Ev::Key(VK_RETURN.0));
            d.type_text("- first");
            d.tell(Ev::Key(VK_RETURN.0));
            d.type_text("second");
            assert_eq!(all(d), "one two|first|second");
            assert_eq!(d.app.doc.look().list, List::Bullet);
            // Out of the list, then up into the paragraph before.
            d.tell(Ev::Key(VK_HOME.0));
            d.tell(Ev::Key(VK_BACK.0));
            assert_eq!(d.app.doc.look().list, List::None);
            d.tell(Ev::Key(VK_BACK.0));
            assert_eq!(all(d), "one two|firstsecond");
            ctrl(d, b'Z'.into());
            assert_eq!(all(d), "one two|first|second");
            // A word with the mouse, made bold with the button.
            let _ = d.draw();
            let c = d.app.page.caret(&d.app.doc, Pos::new(0, 5)).unwrap();
            let (x, y) = (c.x + 1.0, c.y + 4.0);
            d.tell(Ev::Down {
                x,
                y,
                id: Some(PAPER),
                button: Button::Left,
                clicks: 2,
            });
            d.tell(Ev::Up {
                x,
                y,
                button: Button::Left,
            });
            assert_eq!(d.app.doc.text(d.app.doc.selection()), "two");
            d.click((DO, C_BOLD));
            let spans = &d.app.doc.paras[0].spans;
            assert_eq!(
                spans.iter().map(|s| s.style.bold).collect::<Vec<_>>(),
                [false, true]
            );
            d.click((DO, C_COLOR));
            d.click((COLOR, 3));
            assert_eq!(d.app.doc.style().color, Some(COLORS[3]));
            // Arrow keys.
            ctrl(d, VK_HOME.0);
            d.tell(Ev::Key(VK_DOWN.0));
            assert_eq!(d.app.doc.caret.p, 1);
            d.tell(Ev::Key(VK_END.0));
            assert_eq!(d.app.doc.caret, Pos::new(1, 5));
            d.tell(Ev::Key(VK_UP.0));
            d.tell(Ev::Key(VK_UP.0));
            assert_eq!(d.app.doc.caret.p, 0);
            // Closing asks.
            assert!(d.tell(Ev::Close));
            assert!(d.app.ask.is_some());
            let _ = d.draw();
            d.click((ASK, 2));
            assert!(d.app.ask.is_none());
        });
    }

    #[test]
    fn the_font_and_the_colors_are_reached_by_keys() {
        with(|d| {
            d.type_text("red");
            ctrl(d, b'A'.into());
            let ctrl_shift = |d: &mut app::Driver<'_, Write>, vk: u8| {
                (d.mods.ctrl, d.mods.shift) = (true, true);
                let asked = d.tell_asking(Ev::Key(vk.into()));
                (d.mods.ctrl, d.mods.shift) = (false, false);
                asked
            };
            // Ctrl+Shift+F: the fonts, as the font box's menu; Ctrl+F stays Find.
            let (wanted, menu) = ctrl_shift(d, b'F');
            assert!(wanted);
            let n = d.app.fonts.len();
            assert!(menu.is_some_and(|m| m.len() == n), "{n}");
            assert!(d.app.find.is_none());
            // Ctrl+Shift+K: the letters' colors, the keyboard on "Automatic".
            ctrl_shift(d, b'K');
            assert_eq!(d.app.colors, Colors::Letters);
            assert_eq!(d.app.color_key, Some(COLORS.len()));
            let _ = d.draw();
            for k in [VK_DOWN.0, VK_RIGHT.0, VK_RIGHT.0, VK_RIGHT.0] {
                d.tell(Ev::Key(k));
            }
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(d.app.colors, Colors::None);
            assert_eq!(d.app.doc.style().color, Some(COLORS[3]));
            // Again: it begins at that color; Tab goes to the color behind; Space takes one
            // and types nothing.
            ctrl_shift(d, b'K');
            assert_eq!(d.app.color_key, Some(3));
            d.tell(Ev::Key(VK_TAB.0));
            assert_eq!(d.app.colors, Colors::Behind);
            d.tell(Ev::Key(VK_DOWN.0));
            d.tell(Ev::Key(VK_DOWN.0));
            d.tell(Ev::Key(0x20));
            d.tell(Ev::Char(' '));
            assert_eq!(d.app.doc.style().back, Some(COLORS[10]));
            assert_eq!(d.app.doc.text(d.app.doc.selection()), "red");
            // Esc closes it, and the arrows move the caret again.
            ctrl_shift(d, b'K');
            d.tell(Ev::Key(VK_ESCAPE.0));
            assert_eq!(d.app.colors, Colors::None);
        });
        let auto = COLORS.len();
        let (l, r, u, n) = (VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0);
        let steps = |from: usize, keys: &[u16]| keys.iter().fold(from, |a, k| color_step(a, *k));
        assert_eq!(steps(auto, &[l, u]), auto);
        assert_eq!(steps(auto, &[r]), 0);
        assert_eq!(steps(0, &[l]), auto);
        assert_eq!(steps(5, &[n, n]), 15);
        assert_eq!(steps(15, &[u, u]), auto);
        assert_eq!(steps(19, &[r]), 19);
        assert_eq!(steps(9, &[r]), 10);
    }

    #[test]
    fn alt_f_opens_the_file_menu() {
        with(|d| {
            d.mods.alt = true;
            let (wanted, menu) = d.tell_asking(Ev::Key(0x46));
            d.mods.alt = false;
            assert!(wanted);
            assert!(menu.is_some_and(|m| m.len() > 5));
        });
    }

    #[test]
    fn one_text_in_place_of_another() {
        with(|d| {
            d.type_text("a cat, the Cat");
            d.tell(Ev::Key(VK_RETURN.0));
            d.type_text("cats");
            ctrl(d, b'H'.into());
            d.type_text("cat");
            d.tell(Ev::Key(VK_TAB.0));
            d.type_text("dog");
            // The first Enter finds it, the next one replaces it and finds the second.
            d.tell(Ev::Key(VK_RETURN.0));
            d.tell(Ev::Key(VK_RETURN.0));
            assert_eq!(all(d), "a dog, the Cat|cats");
            let _ = d.draw();
            d.click((FIND_BTN, 4));
            assert_eq!(all(d), "a dog, the dog|dogs");
            d.tell(Ev::Key(VK_ESCAPE.0));
            // All of them were one change.
            ctrl(d, b'Z'.into());
            assert_eq!(all(d), "a dog, the Cat|cats");
            // Paragraph by paragraph.
            ctrl(d, VK_END.0);
            ctrl(d, VK_UP.0);
            assert_eq!(d.app.doc.caret, Pos::new(1, 0));
            ctrl(d, VK_UP.0);
            assert_eq!(d.app.doc.caret, Pos::new(0, 0));
        });
    }

    fn down(d: &mut app::Driver<'_, Write>, (x, y): (f32, f32), clicks: u32) {
        d.tell(Ev::Down {
            x,
            y,
            id: Some(PAPER),
            button: Button::Left,
            clicks,
        });
    }

    /// A picture is selected with a click, made smaller by its corner and that taken back,
    /// deleted with the key, and saved and read again.
    #[test]
    fn a_picture_by_the_mouse() {
        with(|d| {
            let r = Renderer::new().unwrap();
            let png = r.encode_picture(&landscape(200, 100), "png").unwrap();
            d.type_text("ab");
            d.tell(Ev::Key(VK_LEFT.0));
            d.app
                .doc
                .insert_picture(Picture::of(png, page::ROOM).unwrap());
            d.tell(Ev::Key(VK_RIGHT.0));
            let _ = d.draw();
            let at = Pos::new(0, 1);
            let b = d.app.page.picture_box(&d.app.doc, at).unwrap();
            assert_eq!((b.w, b.h), (200.0, 100.0));
            // Drawn as it is, there and then: without a window it is decoded where it is drawn.
            let p = d.app.doc.picture_at(at).unwrap().clone();
            assert_eq!(d.app.shown.ready(&p), Some(true));
            down(d, (b.x + 50.0, b.y + 50.0), 1);
            assert_eq!(d.app.doc.picture_selected().map(|s| s.0), Some(at));
            // The bottom right corner, taken halfway in.
            let (hx, hy) = (b.right() - 1.0, b.bottom() - 1.0);
            assert_eq!(d.app.cursor(hx, hy, Some(PAPER)), Cursor::Falling);
            down(d, (hx, hy), 1);
            d.tell(Ev::Move {
                x: b.x + 100.0,
                y: b.y + 20.0,
            });
            d.tell(Ev::Up {
                x: b.x + 100.0,
                y: b.y + 20.0,
                button: Button::Left,
            });
            let _ = d.draw();
            let small = d.app.page.picture_box(&d.app.doc, at).unwrap();
            assert_eq!((small.w.round(), small.h.round()), (100.0, 50.0));
            assert_eq!(d.app.doc.picture_at(at).unwrap().scale, (50, 50));
            ctrl(d, b'Z'.into());
            assert_eq!(d.app.doc.picture_at(at).unwrap().scale, (100, 100));
            ctrl(d, b'Y'.into());
            // Its own size again, from the menu.
            d.tell(Ev::Picked(C_PICTURE_SIZE));
            assert_eq!(d.app.doc.picture_at(at).unwrap().scale, (100, 100));
            // Saved in the file, and read again.
            let dir = std::env::temp_dir().join(format!("crow-write-pic-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join("p.rtf");
            d.app.path = Some(f.clone());
            ctrl(d, b'S'.into());
            d.tell(Ev::Ready);
            assert!(!d.app.doc.dirty());
            let back = file::load(&f).unwrap();
            assert!(back.lost.is_empty());
            let doc = Doc::of(back.paras);
            let (_, q) = doc.pictures().next().unwrap();
            assert!(**q == *p && q.kind == picture::Kind::Png);
            let _ = std::fs::remove_dir_all(&dir);
            // Deleted as a letter is, and back.
            d.tell(Ev::Key(VK_DELETE.0));
            assert_eq!(all(d), "ab");
            ctrl(d, b'Z'.into());
            assert_eq!(d.app.doc.pictures().count(), 1);
            // A right click on its right half selects it, for its menu.
            d.tell(Ev::Key(VK_END.0));
            let _ = d.draw();
            d.tell(Ev::Down {
                x: b.x + 150.0,
                y: b.y + 50.0,
                id: Some(PAPER),
                button: Button::Right,
                clicks: 1,
            });
            assert_eq!(d.app.doc.picture_selected().map(|s| s.0), Some(at));
        });
    }

    /// A picture of 20 MB is decoded on a thread of its own: typing goes on meanwhile.
    #[test]
    fn a_large_picture_keeps_nobody_waiting() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};
        with(|d| {
            let r = Renderer::new().unwrap();
            // Noise, which no PNG makes smaller.
            let (w, h) = (2600u32, 2400u32);
            let mut x = 0x2545_F491u32;
            let mut data = Vec::with_capacity((w * h * 4) as usize);
            for _ in 0..w * h {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                data.extend([x as u8, (x >> 8) as u8, (x >> 16) as u8, 255]);
            }
            let px = crow_render::Pixels {
                width: w,
                height: h,
                data,
            };
            let png = r.encode_picture(&px, "png").unwrap();
            drop(px);
            assert!(png.len() > 20 << 20, "{}", png.len());
            let told = Arc::new(AtomicUsize::new(0));
            let t = told.clone();
            d.app.shown = Shown::new(Some(Arc::new(move || {
                t.fetch_add(1, Ordering::SeqCst);
            })));
            d.app
                .doc
                .insert_picture(Picture::of(png, page::ROOM).unwrap());
            let start = Instant::now();
            let _ = d.draw();
            let p = d.app.doc.pictures().next().unwrap().1.clone();
            // Not decoded where it is drawn: a box is there until it is.
            assert_eq!(d.app.shown.ready(&p), None);
            assert!(start.elapsed() < Duration::from_secs(2));
            let mut slowest = Duration::ZERO;
            for c in "typing goes on".chars() {
                let t = Instant::now();
                d.type_text(&c.to_string());
                let _ = d.draw();
                slowest = slowest.max(t.elapsed());
            }
            assert!(all(d).ends_with("typing goes on"));
            assert!(slowest < Duration::from_secs(1), "{slowest:?}");
            // And then it is there.
            let until = Instant::now() + Duration::from_secs(60);
            while d.app.shown.ready(&p).is_none() && Instant::now() < until {
                if told.load(Ordering::SeqCst) > 0 {
                    d.tell(Ev::Ready);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(d.app.shown.ready(&p), Some(true));
        });
    }

    /// Saved again before the first was written (a file of pictures takes seconds): both are
    /// written, one after the other, and the second is not taken for another program's.
    #[test]
    fn saving_twice_at_once() {
        let dir = std::env::temp_dir().join(format!("crow-write-twice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("b.txt");
        std::fs::write(&p, "one").unwrap();
        with(|d| {
            d.tell(Ev::Dropped(vec![p.clone()]));
            d.tell(Ev::Ready);
            d.type_text("a");
            ctrl(d, b'S'.into());
            d.type_text("b");
            ctrl(d, b'S'.into());
            d.tell(Ev::Ready);
            d.tell(Ev::Ready);
            assert!(
                d.app.note.as_ref().is_some_and(|n| !n.1),
                "{:?}",
                d.app.note
            );
            assert!(!d.app.doc.dirty());
            assert_eq!(std::fs::read_to_string(&p).unwrap(), "abone");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_over_what_is_not_kept_asks() {
        let dir = std::env::temp_dir().join(format!("crow-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.rtf");
        std::fs::write(&p, br"{\rtf1\ansi a{\pict 00}b\par}").unwrap();
        with(|d| {
            d.tell(Ev::Dropped(vec![p.clone()]));
            d.tell(Ev::Ready);
            assert_eq!(all(d), "ab");
            d.type_text("x");
            ctrl(d, b'S'.into());
            assert!(matches!(d.app.ask, Some(Ask::Lossy(..))));
            let _ = d.draw();
            d.click((ASK, 0));
            d.tell(Ev::Ready);
            assert!(!d.app.doc.dirty());
            let r = file::load(&p).unwrap();
            assert!(r.lost.is_empty());
            assert_eq!(r.paras[0].text, "xab");
            // Formatting in a text file.
            let t = p.with_extension("txt");
            std::fs::write(&t, "caf\u{e9}\nb\n").unwrap();
            d.tell(Ev::Dropped(vec![t.clone()]));
            d.tell(Ev::Ready);
            d.type_text("a");
            ctrl(d, b'S'.into());
            d.tell(Ev::Ready);
            assert_eq!(std::fs::read_to_string(&t).unwrap(), "acaf\u{e9}\nb\n");
            // Another program writes it too.
            let other = std::fs::File::options().write(true).open(&t).unwrap();
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
            other.set_modified(later).unwrap();
            d.type_text("z");
            ctrl(d, b'S'.into());
            d.tell(Ev::Ready);
            assert!(d.app.doc.dirty() && d.app.note.as_ref().is_some_and(|n| n.1));
            ctrl(d, b'S'.into());
            d.tell(Ev::Ready);
            assert!(!d.app.doc.dirty());
            ctrl(d, b'A'.into());
            ctrl(d, b'B'.into());
            ctrl(d, b'S'.into());
            assert!(matches!(d.app.ask, Some(Ask::Lossy(..))));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
