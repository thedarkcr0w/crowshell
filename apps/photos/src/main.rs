//! CrowShell Photos: looks at pictures. A native window (Mica, Direct2D) that decodes with the
//! Windows Imaging Component: everything Windows can decode, including camera orientation,
//! color profiles and animated GIFs.
//!
//! Mouse: wheel zooms at the pointer, double-click switches between the whole picture and
//! 100 %, drag moves a zoomed picture, and drags one that isn't zoomed into other programs;
//! the filmstrip and the arrows move through the folder.
//! Keys: Left/Right (or PgUp/PgDn, Backspace/Space), PgUp/PgDn and Up/Down through the pages
//! of a TIFF, Home/End, +/-, Ctrl+0 fit, Ctrl+1 100 %, R rotate (Shift+R or Ctrl+L to the
//! left; Ctrl+. and Ctrl+, as in Windows Photo Viewer), I info, F11 or F fullscreen, F5
//! slideshow, Del to the Recycle Bin, Ctrl+O open, Ctrl+C copy (the file, and the picture for
//! what takes no files), Alt+Enter its properties, Esc back or close.
//!
//! A picture that another program changes, and what comes into its folder or goes, is shown
//! once the window has the keyboard again.
//!
//! `crowshell-photos [--quick] [pictures or folder]` (`--quick`, from Files: Space closes it
//! again) and `crowshell-photos --snapshot out.png [picture]` (`CROWSHELL_SNAPSHOT_INFO=1`
//! with the info card, `CROWSHELL_SNAPSHOT_PAGE=2` a page, `CROWSHELL_SNAPSHOT_ZOOM=1` zoomed, `CROWSHELL_SNAPSHOT_EDIT=1|some|ask`
//! edited, `CROWSHELL_SNAPSHOT_MENU=picture|film|slides` the menu, `CROWSHELL_SNAPSHOT_FILMS=1`
//! with the folder's films).
//!
//! The folder's films are shown too where the menu says so (`photos.ini`, off as in Windows
//! Photo Viewer; Windows 10 and 11's Photos shows them): a picture Windows makes of each, with
//! a play button; Enter, a click on it or a double-click plays it in the program that plays
//! films. The slideshow passes them over.
//!
//! The slideshow's menu (right-click while it runs) pauses it, goes on or back, shuffles,
//! loops or not, and has three speeds (`slides.rs`), as Windows Photo Viewer's did.
//!
//! E edits the picture (`editor.rs`): crop, turn, straighten, colors, size; it is saved as a
//! copy beside it, or over it after a question.
//!
//! Known gaps: rotating is for viewing, until Ctrl+S saves it (a JPEG without encoding it
//! again, `lossless.rs`); moving pictures can't be edited. What WIC has no encoder for (HEIC, WebP, AVIF) is saved as a JPEG or PNG copy.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod edit;
mod editor;
mod loader;
mod lossless;
mod model;
mod slides;
mod view;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Backend, Frame, Photo, Surface};
use crow_ui::menu;
use crow_win32::dwm;
use crow_win32::files::{self, FileOp};
use crow_win32::msg::{self, *};
use crow_win32::{Msg, Placement, Win, Window, WindowClass, WindowHandler, WindowKind};
use crow_win32::{WindowOptions, console, dpi};

use editor::{Did, Editor};
use loader::Loader;
use model::{BAR_H, Hit, Model, name_of};

const CLASS: &str = "CrowShell.Photos";
const MENU_CLASS: &str = "CrowShell.Photos.Menu";
/// A worker finished something.
const READY: u32 = WM_APP + 1;
/// What was dragged out of the window was dropped, or not.
const DRAG_DONE: u32 = WM_APP + 90;
/// So far (in DIPs) the mouse moves with the button down until it drags the picture.
const DRAG_FAR: f32 = 6.0;

/// While something glides or fades.
const T_MOVE: usize = 1;
/// The next frame of an animated picture.
const T_FRAME: usize = 2;
const T_CHROME: usize = 3;
const T_NOTE: usize = 4;
const T_SLIDES: usize = 5;
/// Nothing was drawn for a while.
const T_REST: usize = 6;

/// How long the bars stay over a fullscreen picture after the mouse moved.
const CHROME_MS: u32 = 2200;
const NOTE_MS: u32 = 2600;
const REST_MS: u32 = 700;
/// The largest size a picture is copied in, for what takes no files.
const COPIED: (u32, u32) = (3840, 2160);
/// One wheel notch, or one press of + or -.
const ZOOM_STEP: f32 = 1.25;
const SNAPSHOT_SIZE: (f32, f32) = (1180.0, 760.0);

const MI_COPY: usize = 1;
const MI_COPY_PATH: usize = 2;
const MI_SHOW: usize = 3;
const MI_OPEN_WITH: usize = 4;
const MI_WALLPAPER: usize = 5;
const MI_SLIDES: usize = 6;
const MI_PROPERTIES: usize = 7;
const MI_DELETE: usize = 8;
const MI_EDIT: usize = 9;
const MI_PRINT: usize = 10;
/// The slideshow's menu.
const MI_PAUSE: usize = 11;
const MI_NEXT: usize = 12;
const MI_BACK: usize = 13;
const MI_SHUFFLE: usize = 14;
const MI_LOOP: usize = 15;
const MI_END: usize = 16;
const MI_PLAY: usize = 17;
const MI_FILMS: usize = 18;
/// And one for each of `slides::SPEEDS`.
const MI_SPEED: usize = 20;

/// What a one-off worker sends back.
enum Event {
    Details(PathBuf, Vec<(&'static str, String)>),
    Deleted(PathBuf, Result<bool, String>),
    /// What was chosen to be opened.
    Open(Vec<PathBuf>),
    /// What was read of what was opened the so many'th time.
    Listed(u64, model::Listing),
    /// A picture to be copied, if it can be read.
    Copy(PathBuf, Option<Photo>),
    /// How the open picture's file is now, and what there is in its folder.
    Looked(PathBuf, Option<Stamp>, Vec<PathBuf>),
    Note(String, bool),
    /// A picture to edit, small.
    Editing(PathBuf, Result<Box<Photo>, String>),
    /// It was saved: from which file, into which.
    Saved(PathBuf, Result<PathBuf, String>),
    /// A JPEG was turned without encoding it again.
    Turned(PathBuf, Result<(), String>),
}

/// When a file was written, and how large it is.
type Stamp = (Option<std::time::SystemTime>, u64);

fn stamp(p: &Path) -> Option<Stamp> {
    let md = std::fs::metadata(p).ok()?;
    Some((md.modified().ok(), md.len()))
}

struct App {
    model: Model,
    surface: Option<Surface>,
    loader: Option<Loader>,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    events: (Sender<Event>, Receiver<Event>),
    tracking: bool,
    /// The last point of a drag that moves the picture.
    drag: Option<(f32, f32)>,
    /// Where the button went down on a picture that fits: moving on drags its file.
    grabbed: Option<(f32, f32)>,
    /// Its file is being dragged.
    dragging: bool,
    /// Where the window was before it went fullscreen.
    placement: Option<Placement>,
    /// The pointer in DIPs, to tell a real move from a repeated message.
    pointer: (f32, f32),
    slides: slides::Slides,
    /// What is kept for the next window: the slideshow's ways, films shown or not.
    kept: crow_config::photos::Photos,
    quick: bool,
    /// The picture whose details were asked for.
    detailed: Option<PathBuf>,
    /// How the open picture's file was.
    stamp: Option<(PathBuf, Stamp)>,
    editor: Option<Editor>,
    /// How many times something was opened; and what is still to be read on a thread, at the
    /// start.
    asked: u64,
    unread: Option<Vec<PathBuf>>,
}

impl App {
    fn size(&self, win: Win) -> (f32, f32) {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// After anything changed: ask the workers for what is missing now, and repaint.
    fn refresh(&mut self, win: Win) {
        let size = self.size(win);
        self.model.settle(size);
        if let Some(l) = &self.loader {
            l.want(self.model.jobs());
            l.want_thumbs(self.model.thumb_jobs());
        }
        if self.model.info {
            self.ask_details(win);
        }
        if self.model.animating() {
            win.set_timer(T_MOVE, 10);
        }
        win.invalidate();
    }

    /// A different picture is open.
    fn opened(&mut self, win: Win) {
        match self.model.current() {
            Some(p) => win.set_title(&format!("{} - Photos", name_of(p))),
            None => win.set_title("Photos"),
        }
        self.detailed = None;
        self.look(win, false);
        self.play(win);
        if self.slides.on && !self.slides.paused {
            win.set_timer(T_SLIDES, self.slides.ms());
        }
        self.refresh(win);
    }

    /// Looks whether the open picture is still as it was, and (`around`) its folder.
    fn look(&self, win: Win, around: bool) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        let folder = self.model.folder.clone().filter(|_| around);
        let films = self.model.films;
        self.work(win, move || {
            let there = folder.map_or_else(Vec::new, |d| model::pictures_in(&d, films));
            Some(Event::Looked(p.clone(), stamp(&p), there))
        });
    }

    fn looked(&mut self, win: Win, p: PathBuf, now: Option<Stamp>, there: Vec<PathBuf>) {
        if self.editor.is_some() || self.model.current() != Some(&p) {
            return;
        }
        let Some(now) = now else {
            // It was there: it is gone.
            if self.stamp.as_ref().is_some_and(|s| s.0 == p) {
                let size = self.size(win);
                self.model.remove(&p, size);
                self.note(win, format!("{} is not there any more", name_of(&p)), false);
                self.opened(win);
            }
            return;
        };
        let before = self.stamp.replace((p.clone(), now));
        if before.is_some_and(|(q, s)| q == p && s != now) {
            self.model.changed(&p);
            self.detailed = None;
            self.refresh(win);
        }
        if self.model.listed(there) {
            self.refresh(win);
        }
    }

    fn ask_open(&self, win: Win) {
        let owner = win.hwnd();
        let folder = self.model.folder.clone();
        self.work(win, move || {
            let kinds = [("Pictures", model::PATTERNS), ("All files", "*.*")];
            let v = crow_win32::pick::open(Some(owner), &kinds, folder.as_deref(), true);
            (!v.is_empty()).then_some(Event::Open(v))
        });
    }

    /// Opens other pictures: one with all there are in its folder, or only these.
    fn open(&mut self, win: Win, files: &[PathBuf]) {
        if self.editor.is_some() {
            return self.note(win, "This picture is being edited", true);
        }
        if files.is_empty() {
            return;
        }
        self.asked += 1;
        if files.iter().all(|p| model::near(p)) {
            self.model
                .show_listing(model::listing(files, self.model.films));
        } else {
            // What is not on a drive of the PC's own is read on a thread: a folder on a share
            // takes a while, and one that is gone 20 s. Its pictures are shown meanwhile.
            self.model
                .show_listing(model::at_once(files, self.model.films));
            self.read_listing(win, files.to_vec());
        }
        self.model.start_over();
        self.opened(win);
    }

    fn read_listing(&self, win: Win, files: Vec<PathBuf>) {
        let (n, films) = (self.asked, self.model.films);
        self.work(win, move || {
            Some(Event::Listed(n, model::listing(&files, films)))
        });
    }

    /// What was opened was read: the picture that is open stays. While it is edited, after.
    fn listed(&mut self, win: Win, n: u64, l: model::Listing) {
        if n != self.asked {
            return;
        }
        let shown = self.model.read_listing(l);
        self.listing_shown(win, shown);
    }

    fn listing_shown(&mut self, win: Win, shown: Option<bool>) {
        let Some(same) = shown else { return };
        if !same {
            self.model.start_over();
        }
        self.opened(win);
    }

    /// Runs an animated picture.
    fn play(&self, win: Win) {
        match self.model.frame_ms() {
            Some(ms) => win.set_timer(T_FRAME, ms),
            None => win.kill_timer(T_FRAME),
        }
    }

    fn go(&mut self, win: Win, i: usize) {
        let before = self.model.index;
        let size = self.size(win);
        self.model.show(i, size);
        if self.model.index != before {
            self.opened(win);
        }
    }

    fn next(&mut self, win: Win) {
        self.go(win, self.model.index + 1);
    }

    fn prev(&mut self, win: Win) {
        self.go(win, self.model.index.saturating_sub(1));
    }

    fn ask_details(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        if self.detailed.as_ref() == Some(&p) {
            return;
        }
        self.detailed = Some(p.clone());
        self.work(win, move || Some(Event::Details(p.clone(), details(&p))));
    }

    /// Runs `f` on a thread with its own COM apartment; what it returns comes back here.
    fn work(&self, win: Win, f: impl FnOnce() -> Option<Event> + Send + 'static) {
        let tx = self.events.0.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            let _com = crow_win32::com::init_sta();
            if let Some(e) = f()
                && tx.send(e).is_ok()
            {
                win.post(READY, 0, 0);
            }
        });
        if let Err(e) = spawned {
            eprintln!("worker not started: {e}");
        }
    }

    fn note(&mut self, win: Win, text: impl Into<String>, bad: bool) {
        self.model.note = Some((text.into(), bad));
        win.set_timer(T_NOTE, NOTE_MS);
        win.invalidate();
    }

    /// Something came back from a worker.
    fn ready(&mut self, win: Win) {
        let Some(l) = &self.loader else { return };
        let (done, thumbs) = (l.take(), l.take_thumbs());
        let mut open = false;
        for d in done {
            open |= self.model.loaded(&d.job, d.result);
        }
        for (p, b) in thumbs {
            self.model.add_thumb(p, b);
        }
        let events: Vec<Event> = self.events.1.try_iter().collect();
        for e in events {
            match e {
                Event::Details(p, d) => {
                    if self.model.current() == Some(&p) {
                        self.model.details = d;
                    }
                }
                Event::Deleted(p, Ok(true)) => {
                    let size = self.size(win);
                    self.model.remove(&p, size);
                    self.note(win, "Moved to the Recycle Bin", false);
                    self.opened(win);
                }
                Event::Deleted(_, Ok(false)) => {}
                Event::Deleted(p, Err(e)) => {
                    self.note(win, format!("Can't delete {}: {e}", name_of(&p)), true);
                }
                Event::Note(t, bad) => self.note(win, t, bad),
                Event::Open(files) => self.open(win, &files),
                Event::Listed(n, l) => self.listed(win, n, l),
                Event::Copy(p, picture) => self.copied(win, &p, picture),
                Event::Looked(p, now, there) => self.looked(win, p, now, there),
                Event::Editing(p, Ok(small)) => self.start_editing(win, &p, *small),
                Event::Editing(_, Err(e)) => self.note(win, e, true),
                Event::Saved(from, Ok(to)) => self.saved(win, &from, to),
                Event::Turned(p, Ok(())) => {
                    self.stamp = None;
                    self.model.changed(&p);
                    self.note(win, "Saved turned, with no loss of quality", false);
                    self.opened(win);
                }
                Event::Turned(_, Err(e)) => self.note(win, format!("Not saved: {e}"), true),
                Event::Saved(_, Err(e)) => {
                    if let Some(ed) = &mut self.editor {
                        ed.busy = false;
                    }
                    self.note(win, format!("Not saved: {e}"), true);
                }
            }
        }
        if open {
            self.play(win);
        }
        self.refresh(win);
    }

    fn set_fullscreen(&mut self, win: Win, on: bool) {
        if on == self.model.fullscreen {
            return;
        }
        if on {
            self.placement = win.enter_fullscreen();
            if self.placement.is_none() {
                return;
            }
            win.set_timer(T_CHROME, CHROME_MS);
        } else {
            if let Some(p) = self.placement.take() {
                win.leave_fullscreen(&p);
            }
            win.kill_timer(T_CHROME);
            self.set_slides(win, false);
        }
        self.model.chrome = true;
        self.model.fullscreen = on;
        self.refresh(win);
    }

    fn set_slides(&mut self, win: Win, on: bool) {
        self.slides.on = on;
        if on {
            self.slides.start();
            self.model.chrome = false;
            win.set_timer(T_SLIDES, self.slides.ms());
        } else {
            win.kill_timer(T_SLIDES);
        }
        win.invalidate();
    }

    fn start_slides(&mut self, win: Win) {
        if self.model.pics.len() > 1 {
            self.set_fullscreen(win, true);
            self.set_slides(win, self.model.fullscreen);
        }
    }

    fn delete(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        let owner = win.hwnd();
        self.work(win, move || {
            let one = std::slice::from_ref(&p);
            // In Files' windows, or Windows' where Files is missing.
            let r = match crow_win32::filesapp::recycle(one) {
                Ok(all) => Ok(all || !p.exists()),
                Err(_) => {
                    files::perform(Some(owner), FileOp::Recycle, one, None).map_err(|e| e.message())
                }
            };
            Some(Event::Deleted(p, r))
        });
    }

    // --- Editing ----------------------------------------------------------------------------

    fn edit(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        if self.editor.is_some() {
            return;
        }
        if self.model.frame_ms().is_some() {
            return self.note(win, "Moving pictures can't be edited", true);
        }
        if self.model.film() {
            return self.note(win, "Films can't be edited here", true);
        }
        self.set_fullscreen(win, false);
        self.work(win, move || {
            let small = crow_render::Renderer::new().and_then(|r| {
                let path = p.to_string_lossy();
                r.decode_photo(&path, editor::SMALL, 0)
            });
            let small = small.map_err(|e| e.message().trim().to_string());
            Some(Event::Editing(p, small.map(Box::new)))
        });
    }

    fn start_editing(&mut self, win: Win, p: &Path, small: Photo) {
        // Not if another picture was opened since.
        if self.model.current().map(PathBuf::as_path) != Some(p) || self.editor.is_some() {
            return;
        }
        let turns = self.model.turns_of(p);
        let made = Editor::new(&self.model.renderer, p, small.full, small.pixels, turns);
        match made {
            Ok(e) => {
                self.editor = Some(e);
                self.model.editing = true;
                self.model.hover = None;
                self.set_slides(win, false);
            }
            Err(e) => eprintln!("editor: {e}"),
        }
        win.invalidate();
    }

    fn stop_editing(&mut self, win: Win) {
        self.editor = None;
        let shown = self.model.edited();
        self.listing_shown(win, shown);
        win.invalidate();
    }

    fn saved(&mut self, win: Win, from: &Path, to: PathBuf) {
        self.stop_editing(win);
        self.stamp = None;
        let name = name_of(&to);
        if to == from {
            self.model.changed(from);
        } else {
            let size = self.size(win);
            self.model.added(to, size);
        }
        self.note(win, format!("Saved as {name}"), false);
        self.opened(win);
    }

    fn did(&mut self, win: Win, did: Did) {
        match did {
            Did::Nothing => {}
            Did::Redraw => win.invalidate(),
            Did::Leave => self.stop_editing(win),
            Did::Save { over } => {
                let Some(e) = &mut self.editor else { return };
                e.busy = true;
                let (path, edit) = (e.path.clone(), e.edit.clone());
                win.invalidate();
                let doing = crow_ui::doing::Doing::begin();
                self.work(win, move || {
                    let _doing = doing;
                    let r = editor::save(&path, &edit, over);
                    Some(Event::Saved(path, r))
                });
            }
        }
    }

    /// What happens while a picture is edited: the editor's, when it wants it.
    fn editing(&mut self, win: Win, m: &Msg) -> Option<isize> {
        let size = self.size(win);
        let e = self.editor.as_mut()?;
        let client = || Self::point(win, m);
        let did = match m.id {
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let twice = m.id == WM_LBUTTONDBLCLK;
                let did = e.down(&self.model.renderer, client(), size, twice);
                if e.dragging() {
                    win.set_capture();
                }
                did
            }
            WM_LBUTTONUP => {
                if e.dragging() {
                    win.release_capture();
                }
                e.up()
            }
            WM_MOUSEMOVE => {
                let at = client();
                let did = e.moved(at, size);
                // A caption button it came from.
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
                self.pointer = at;
                did
            }
            WM_SETCURSOR if m.over_client() => {
                crow_win32::cursor::set(e.cursor(self.pointer, size));
                return Some(1);
            }
            WM_MOUSEWHEEL => {
                let (sx, sy) = m.point();
                let (cx, cy) = win.screen_to_client(sx, sy);
                let d = win.dpi();
                let at = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
                e.wheel(m.wheel_delta() as f32 / 120.0, at, size)
            }
            WM_KEYDOWN => e.key(m.vkey(), msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT)),
            WM_CHAR => match char::from_u32(m.wparam as u32) {
                Some(c) => e.char(c, Some(win)),
                None => Did::Nothing,
            },
            WM_RBUTTONUP | WM_XBUTTONUP => Did::Nothing,
            // What was changed is not lost without a word.
            WM_CLOSE if e.leave() == Did::Redraw => Did::Redraw,
            _ => return None,
        };
        self.did(win, did);
        Some(0)
    }

    fn rotate(&mut self, win: Win, left: bool) {
        if self.model.film() {
            return self.note(win, "Films can't be turned here", true);
        }
        for _ in 0..if left { 3 } else { 1 } {
            self.model.rotate();
        }
        self.turned(win);
        self.refresh(win);
    }

    /// Says how a picture that was turned stays so.
    fn turned(&mut self, win: Win) {
        let turned = |p: &PathBuf| self.model.turns_of(p) != 0;
        if self.model.current().is_some_and(turned) && self.model.frame_ms().is_none() {
            self.note(win, "Ctrl+S saves it turned", false);
        }
    }

    /// Saves the picture as it was turned: over the file, or as a copy where its kind can't
    /// be written.
    fn save_turned(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        let turns = self.model.turns_of(&p);
        if turns == 0 {
            return self.note(win, "There is nothing to save", false);
        }
        if self.model.frame_ms().is_some() {
            return self.note(win, "Moving pictures can't be edited", true);
        }
        let doing = crow_ui::doing::Doing::begin();
        self.work(win, move || {
            let _doing = doing;
            // A JPEG keeps its picture as it is: only which way is up changes.
            if lossless::is_jpeg(&p) {
                let turned = std::fs::read(&p)
                    .map_err(|e| e.to_string())
                    .map(|b| lossless::turn(&b, turns));
                match turned {
                    Ok(Ok(b)) => {
                        let r = crow_win32::saving::over_with(&p, &b).map_err(|e| e.to_string());
                        return Some(Event::Turned(p, r));
                    }
                    Err(e) => return Some(Event::Turned(p, Err(e))),
                    Ok(Err(why)) => eprintln!("not turned losslessly: {why:?}"),
                }
            }
            let edit = edit::Edit {
                turns,
                ..Default::default()
            };
            let r = editor::save(&p, &edit, lossless::turned_over(&p));
            Some(Event::Saved(p, r))
        });
    }

    fn copy(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        if self.model.film() {
            return self.copied(win, &p, None);
        }
        let (turns, page) = (self.model.turns_of(&p), self.model.page_of(&p));
        self.work(win, move || {
            let picture = crow_render::Renderer::new()
                .and_then(|r| r.decode_page(&p.to_string_lossy(), page, COPIED, turns))
                .ok();
            Some(Event::Copy(p, picture))
        });
    }

    fn copied(&mut self, win: Win, p: &Path, picture: Option<Photo>) {
        let r = match picture {
            Some(photo) => {
                let dib = crow_win32::capture::to_dib(&crow_win32::shell::Bgra {
                    width: photo.pixels.width,
                    height: photo.pixels.height,
                    data: crow_render::on_white(&photo.pixels.data),
                });
                crow_win32::clipboard::set_picture(win, p, &dib)
            }
            None => crow_win32::clipboard::set_files(win, &[p.to_path_buf()], false),
        };
        match r {
            Ok(()) => self.note(win, "Copied", false),
            Err(e) => self.note(win, format!("Can't copy: {}", e.message()), true),
        }
    }

    /// Plays the film that is open, in the program that plays films.
    fn play_film(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned().filter(|_| self.model.film()) else {
            return;
        };
        self.work(win, move || {
            let r = crow_win32::shell::open(&p.to_string_lossy());
            r.err()
                .map(|e| Event::Note(format!("Can't play it: {}", e.message()), true))
        });
    }

    /// Keeps what is kept for the next window.
    fn keep(&self) {
        if let Err(e) = self.kept.save() {
            eprintln!("photos.ini not saved: {e}");
        }
    }

    /// The picture's menu, at a screen point; while the slideshow runs, the slideshow's.
    fn open_menu(&mut self, win: Win, at: (i32, i32)) {
        if self.model.current().is_none() {
            return;
        }
        if self.menu.is_none() {
            self.menu = create_menu().ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        *mailbox.borrow_mut() = Some(menu::Request {
            entries: menu_entries(
                self.slides.on.then_some(&self.slides),
                self.model.film(),
                self.model.films,
            ),
            at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
    }

    fn picked(&mut self, win: Win, id: usize) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        if self.model.film() && matches!(id, MI_PRINT | MI_WALLPAPER) {
            return self.note(win, "That is for pictures, not films", true);
        }
        match id {
            MI_COPY => self.copy(win),
            MI_PLAY => self.play_film(win),
            MI_FILMS => {
                self.kept.films = !self.kept.films;
                self.model.films = self.kept.films;
                self.keep();
                self.look(win, true);
            }
            MI_COPY_PATH => match crow_win32::clipboard::set_text(win, &p.to_string_lossy()) {
                Ok(()) => self.note(win, "Path copied", false),
                Err(e) => self.note(win, format!("Can't copy: {}", e.message()), true),
            },
            MI_SHOW => {
                if let Err(e) = crow_win32::filesapp::show(&p) {
                    self.note(win, format!("Can't open Files: {e}"), true);
                }
            }
            // Files' window, as Files has it: Windows' own needs Explorer.
            MI_OPEN_WITH => {
                if crow_win32::filesapp::open_with(&p).is_err() {
                    self.work(win, move || {
                        let r = crow_win32::defaults::open_with(None, &p);
                        r.err().map(|e| Event::Note(e.message(), true))
                    });
                }
            }
            MI_WALLPAPER => self.work(win, move || {
                Some(match crow_win32::wallpaper::set_all(&p.to_string_lossy()) {
                    Ok(()) => Event::Note("Wallpaper set".into(), false),
                    Err(e) => Event::Note(format!("Can't set it: {}", e.message()), true),
                })
            }),
            MI_EDIT => self.edit(win),
            MI_PRINT => {
                if let Err(e) = crow_ui::print::files(&[p]) {
                    self.note(win, format!("Can't print: {}", e.message()), true);
                }
            }
            MI_SLIDES => self.start_slides(win),
            MI_PROPERTIES => {
                let ours = crow_win32::filesapp::properties(std::slice::from_ref(&p));
                if ours.is_err() && !files::properties(win, &p.to_string_lossy()) {
                    self.note(win, "Properties are not available here", true);
                }
            }
            MI_DELETE => self.delete(win),
            MI_PAUSE => {
                self.slides.paused = !self.slides.paused;
                if self.slides.paused {
                    win.kill_timer(T_SLIDES);
                    self.note(win, "Slideshow paused", false);
                } else {
                    win.set_timer(T_SLIDES, self.slides.ms());
                }
            }
            MI_NEXT => self.next_slide(win),
            MI_BACK => self.prev(win),
            MI_SHUFFLE => {
                self.slides.set_shuffle(!self.slides.shuffle);
                self.kept.shuffle = self.slides.shuffle;
                self.keep();
            }
            MI_LOOP => {
                self.slides.looping = !self.slides.looping;
                self.kept.looping = self.slides.looping;
                self.keep();
            }
            MI_END => self.set_fullscreen(win, false),
            _ if (MI_SPEED..MI_SPEED + slides::SPEEDS.len()).contains(&id) => {
                self.slides.speed = id - MI_SPEED;
                self.kept.slide_speed = self.slides.speed as u8;
                self.keep();
                if self.slides.on && !self.slides.paused {
                    win.set_timer(T_SLIDES, self.slides.ms());
                }
            }
            _ => {}
        }
    }

    /// The slideshow's next picture; at the end of one that doesn't loop, it is over.
    /// Films are passed over.
    fn next_slide(&mut self, win: Win) {
        let (mut at, len) = (self.model.index, self.model.pics.len());
        for _ in 0..len {
            match self.slides.next(at, len) {
                Some(i) if self.model.pics.get(i).is_some_and(|p| model::is_film(p)) => at = i,
                Some(i) => return self.go(win, i),
                None => break,
            }
        }
        self.set_fullscreen(win, false);
    }

    fn click(&mut self, win: Win, h: Hit) {
        let size = self.size(win);
        match h {
            Hit::ZoomOut => self.model.zoom_by(1.0 / ZOOM_STEP, None, size),
            Hit::ZoomIn => self.model.zoom_by(ZOOM_STEP, None, size),
            Hit::ZoomReset if self.model.fitted => self.model.zoom_actual(None, size),
            Hit::ZoomReset => self.model.zoom_fit(size),
            Hit::Edit => return self.edit(win),
            Hit::Rotate => return self.rotate(win, false),
            Hit::Play => return self.play_film(win),
            Hit::Delete => self.delete(win),
            Hit::Info => self.model.info = !self.model.info,
            Hit::Full => self.set_fullscreen(win, !self.model.fullscreen),
            Hit::Menu => {
                let d = win.dpi();
                let (x, y) = self.pointer;
                let at = win.client_to_screen(dpi::to_px(x, d), dpi::to_px(y, d));
                self.open_menu(win, at);
            }
            Hit::Prev => return self.prev(win),
            Hit::Next => return self.next(win),
            Hit::Thumb(i) => return self.go(win, i),
            Hit::Stage | Hit::Minimize | Hit::Maximize | Hit::CloseWindow => return,
        }
        self.refresh(win);
    }

    fn key(&mut self, win: Win, vk: u16) -> bool {
        let size = self.size(win);
        let (ctrl, shift) = (msg::key_down(VK_CONTROL), msg::key_down(VK_SHIFT));
        match vk {
            _ if vk == VK_ESCAPE.0 => {
                if self.model.fullscreen {
                    self.set_fullscreen(win, false);
                } else {
                    win.close();
                }
            }
            0x20 if self.quick => win.close(),
            // Through the pages of a file with several, and from the last on to the next file.
            _ if vk == VK_DOWN.0 || vk == VK_NEXT.0 => {
                if self.model.turn_page(1) {
                    self.refresh(win);
                } else if vk == VK_NEXT.0 {
                    self.next(win);
                }
            }
            _ if vk == VK_UP.0 || vk == VK_PRIOR.0 => {
                if self.model.turn_page(-1) {
                    self.refresh(win);
                } else if vk == VK_PRIOR.0 {
                    self.prev(win);
                }
            }
            _ if vk == VK_LEFT.0 || vk == VK_BACK.0 => self.prev(win),
            _ if vk == VK_RIGHT.0 || vk == 0x20 => self.next(win),
            _ if vk == VK_HOME.0 => self.go(win, 0),
            _ if vk == VK_END.0 => self.go(win, self.model.pics.len().saturating_sub(1)),
            0x2E => self.delete(win),
            _ if vk == VK_RETURN.0 && self.model.film() => self.play_film(win),
            0x43 if ctrl => self.copy(win),
            0x50 if ctrl => self.picked(win, MI_PRINT),
            0x30 | 0x60 if ctrl => {
                self.model.zoom_fit(size);
                self.refresh(win);
            }
            0x31 | 0x61 if ctrl => {
                self.model.zoom_actual(None, size);
                self.refresh(win);
            }
            0xBB | 0x6B => self.click(win, Hit::ZoomIn),
            0xBD | 0x6D => self.click(win, Hit::ZoomOut),
            0x57 if ctrl => win.close(),            // Ctrl+W
            0x45 => self.edit(win),                 // E, Ctrl+E
            0x52 => self.rotate(win, shift),        // R, Ctrl+R
            0x4C if ctrl => self.rotate(win, true), // Ctrl+L
            // Windows Photo Viewer's: Ctrl+. clockwise, Ctrl+, the other way.
            0xBE if ctrl => self.rotate(win, false),
            0xBC if ctrl => self.rotate(win, true),
            0x53 if ctrl => self.save_turned(win), // Ctrl+S
            0x4F if ctrl => self.ask_open(win),    // Ctrl+O
            0x5D => {
                // The menu key.
                let (w, h) = win.client_size_px();
                let at = win.client_to_screen(w as i32 / 2, h as i32 / 2);
                self.open_menu(win, at);
            }
            0x49 if !ctrl => self.click(win, Hit::Info), // I
            0x46 if !ctrl => self.click(win, Hit::Full), // F
            0x7A => self.click(win, Hit::Full),          // F11
            _ if vk == VK_F5.0 => self.start_slides(win),
            _ => return false,
        }
        true
    }

    /// Where the window's frame is: resize edges at the top, the caption buttons, the tools
    /// (client), and the free title bar (caption: drag, double-click, window menu).
    fn hit_test(&self, win: Win, m: &Msg) -> Option<isize> {
        if self.model.fullscreen {
            return Some(HTCLIENT);
        }
        let (sx, sy) = m.point();
        let (cx, cy) = win.screen_to_client(sx, sy);
        let (w, h) = win.client_size_px();
        if cx < 0 || cy < 0 || cx >= w as i32 || cy >= h as i32 {
            return None; // the side and bottom borders: Windows' own
        }
        let frame = crow_win32::window::frame_thickness(win.dpi());
        if !win.hwnd().is_maximized() && cy < frame {
            return Some(if cx < 2 * frame {
                HTTOPLEFT
            } else if cx >= w as i32 - 2 * frame {
                HTTOPRIGHT
            } else {
                HTTOP
            });
        }
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
        if y >= BAR_H {
            return Some(HTCLIENT);
        }
        Some(match self.model.hit(self.size(win), x, y) {
            Some(Hit::Minimize) => HTMINBUTTON,
            Some(Hit::Maximize) => HTMAXBUTTON,
            Some(Hit::CloseWindow) => HTCLOSE,
            Some(_) => HTCLIENT,
            None => HTCAPTION,
        })
    }

    fn paint(&mut self, win: Win) {
        let size = self.size(win);
        self.model.maximized = win.hwnd().is_maximized();
        self.model.dpr = win.dpi() as f32 / 96.0;
        if self.model.settle(size)
            && let Some(l) = &self.loader
        {
            l.want(self.model.jobs());
        }
        let App {
            model,
            surface,
            editor,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        match win.paint(|| surface.draw(&model.renderer, |c| draw(c, model, editor, size))) {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => win.set_timer(T_REST, REST_MS),
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn mouse_move(&mut self, win: Win, at: (f32, f32)) {
        if !self.tracking {
            win.track_mouse_leave();
            self.tracking = true;
        }
        let moved = at != self.pointer;
        let size = self.size(win);
        if let Some(from) = self.drag {
            self.drag = Some(at);
            self.model.pan(at.0 - from.0, at.1 - from.1, size);
            win.invalidate();
        }
        if let Some(from) = self.grabbed
            && (at.0 - from.0).hypot(at.1 - from.1) > DRAG_FAR
        {
            self.grabbed = None;
            win.release_capture();
            self.drag_out(win);
        }
        self.pointer = at;
        if self.model.fullscreen && moved {
            if !self.model.chrome {
                self.model.chrome = true;
                win.invalidate();
            }
            win.set_timer(T_CHROME, CHROME_MS);
        }
        let hit = self.model.hit(size, at.0, at.1);
        if hit != self.model.hover {
            self.model.hover = hit;
            win.invalidate();
        }
    }

    /// Drags the picture's file out of the window, on a thread of its own: that takes until
    /// it is dropped.
    fn drag_out(&mut self, win: Win) {
        let Some(p) = self.model.current().cloned() else {
            return;
        };
        let owner = win.hwnd();
        let spawned = std::thread::Builder::new()
            .name("photos-drag".into())
            .spawn(move || {
                let r = crow_win32::com::init_ole()
                    .and_then(|_ole| crow_win32::dragdrop::drag_files(owner, &[p]));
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

    fn timer(&mut self, win: Win, id: usize) {
        match id {
            T_MOVE => {
                if !self.model.animating() {
                    win.kill_timer(T_MOVE);
                }
                win.invalidate();
            }
            T_FRAME if !win.hwnd().is_minimized() => {
                match self.model.step() {
                    Some(ms) => win.set_timer(T_FRAME, ms),
                    None => win.kill_timer(T_FRAME),
                }
                win.invalidate();
            }
            T_CHROME => {
                win.kill_timer(T_CHROME);
                // Not while the pointer is on one of the bars.
                let on_picture = matches!(self.model.hover, Some(Hit::Stage) | None);
                if self.model.fullscreen && on_picture {
                    self.model.chrome = false;
                    win.invalidate();
                }
            }
            T_NOTE => {
                win.kill_timer(T_NOTE);
                self.model.note = None;
                win.invalidate();
            }
            T_REST => {
                win.kill_timer(T_REST);
                self.model.rest();
                if let Some(s) = &mut self.surface {
                    s.trim();
                }
            }
            T_SLIDES => self.next_slide(win),
            _ => {}
        }
    }

    fn wheel(&mut self, win: Win, m: &Msg) {
        let size = self.size(win);
        let (sx, sy) = m.point();
        let (cx, cy) = win.screen_to_client(sx, sy);
        let d = win.dpi();
        let (x, y) = (dpi::to_dips(cx, d), dpi::to_dips(cy, d));
        let notches = m.wheel_delta() as f32 / 120.0;
        let strip = self.model.layout(size).strip;
        if strip.is_some_and(|s| s.contains(x, y)) {
            if notches > 0.0 {
                self.prev(win);
            } else {
                self.next(win);
            }
        } else {
            let by = ZOOM_STEP.powf(notches);
            self.model.zoom_by(by, Some((x, y)), size);
            self.refresh(win);
        }
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if self.editor.is_some()
            && let Some(r) = self.editing(win, &m)
        {
            return Some(r);
        }
        match m.id {
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.model.opaque = !crow_ui::glass::dress(win);
                win.invalidate();
                return Some(0);
            }
            WM_CREATE => {
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                self.model.opaque = !crow_ui::glass::dress(win);
                self.surface = Some(Surface::new(win, Backend::Hardware));
                win.set_custom_caption();
                win.accept_files();
                self.model.dpr = win.dpi() as f32 / 96.0;
                self.loader = Some(Loader::start(win, READY));
                if let Some(files) = self.unread.take() {
                    self.read_listing(win, files);
                }
                self.opened(win);
            }
            READY => self.ready(win),
            WM_TIMER => self.timer(win, m.wparam),
            WM_NCHITTEST => return self.hit_test(win, &m),
            WM_NCMOUSEMOVE => {
                let h = caption_hit(m.wparam as isize);
                if h.is_some() {
                    win.track_mouse_leave_nonclient();
                }
                if h != self.model.hover {
                    self.model.hover = h;
                    win.invalidate();
                }
                return h.map(|_| 0);
            }
            WM_NCMOUSELEAVE => {
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                caption_hit(m.wparam as isize)?;
            }
            WM_NCLBUTTONUP => match caption_hit(m.wparam as isize)? {
                Hit::Minimize => win.post(WM_SYSCOMMAND, SC_MINIMIZE, 0),
                Hit::Maximize if win.hwnd().is_maximized() => {
                    win.post(WM_SYSCOMMAND, SC_RESTORE, 0);
                }
                Hit::Maximize => win.post(WM_SYSCOMMAND, SC_MAXIMIZE, 0),
                _ => win.close(),
            },
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => self.paint(win),
            WM_SIZE if m.wparam == SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
                self.model.release();
            }
            WM_SIZE => self.refresh(win),
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                self.model.dpr = m.new_dpi() as f32 / 96.0;
                self.refresh(win);
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.model.focused = m.id == WM_SETFOCUS;
                if self.model.focused {
                    self.look(win, true);
                }
                win.invalidate();
                return None;
            }
            WM_KEYDOWN => return self.key(win, m.vkey()).then_some(0),
            // Shift+F10 is the menu key too.
            WM_SYSKEYDOWN if m.vkey() == VK_F10.0 && msg::key_down(VK_SHIFT) => {
                return self.key(win, VK_APPS.0).then_some(0);
            }
            WM_SYSKEYDOWN if m.vkey() == VK_RETURN.0 => self.picked(win, MI_PROPERTIES),
            // Windows would beep.
            WM_SYSCHAR if m.wparam == usize::from(VK_RETURN.0) => {}
            // The picture itself, dragged and dropped here.
            WM_DROPFILES if self.dragging => drop(m.dropped_files()),
            WM_DROPFILES => self.open(win, &m.dropped_files()),
            WM_MOUSEMOVE => {
                let at = Self::point(win, &m);
                self.mouse_move(win, at);
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.drag.is_none() && self.model.hover.take().is_some() {
                    win.invalidate();
                }
            }
            WM_LBUTTONDOWN => {
                let size = self.size(win);
                let at = Self::point(win, &m);
                self.pointer = at;
                match self.model.hit(size, at.0, at.1) {
                    Some(Hit::Stage) if self.model.pannable(size) => {
                        self.drag = Some(at);
                        win.set_capture();
                    }
                    Some(Hit::Stage) if !self.dragging => {
                        if self.model.on_picture(at.0, at.1, size) {
                            self.grabbed = Some(at);
                            win.set_capture();
                        }
                    }
                    Some(h) => self.click(win, h),
                    None => {}
                }
            }
            DRAG_DONE => {
                self.dragging = false;
                // It may have been moved away.
                self.look(win, true);
            }
            WM_LBUTTONUP => {
                if self.grabbed.take().is_some() {
                    win.release_capture();
                }
                if self.drag.take().is_some() {
                    win.release_capture();
                }
            }
            WM_LBUTTONDBLCLK => {
                let size = self.size(win);
                let at = Self::point(win, &m);
                match self.model.hit(size, at.0, at.1) {
                    Some(Hit::Stage) if self.model.film() => self.play_film(win),
                    Some(Hit::Stage) => {
                        self.model.zoom_toggle(at, size);
                        self.refresh(win);
                    }
                    Some(h) => self.click(win, h), // a fast second click
                    None => {}
                }
            }
            WM_RBUTTONUP => {
                let (x, y) = m.point();
                let at = win.client_to_screen(x, y);
                self.open_menu(win, at);
            }
            WM_XBUTTONUP => {
                // The mouse's back and forward buttons.
                if m.wparam >> 16 == 1 {
                    self.prev(win);
                } else {
                    self.next(win);
                }
                return Some(1);
            }
            WM_MOUSEWHEEL => self.wheel(win, &m),
            menu::PICKED => self.picked(win, m.wparam),
            WM_ENDSESSION if m.wparam != 0 => {
                crow_ui::place::keep(win, CLASS);
            }
            WM_CLOSE => {
                crow_ui::place::keep(win, CLASS);
                return None;
            }
            WM_DESTROY => {
                self.loader = None;
                self.menu = None;
                msg::post_quit(0);
            }
            _ => return None,
        }
        Some(0)
    }
}

/// The window, and the editor in it.
fn draw(
    c: &mut crow_render::Canvas<'_>,
    model: &Model,
    editor: &mut Option<Editor>,
    size: (f32, f32),
) {
    model.draw(c, size);
    if let Some(e) = editor {
        e.draw(c, &model.renderer, size);
        model.draw_note(c, &model.layout(size));
    }
}

/// The caption button a non-client hit code stands for.
fn caption_hit(code: isize) -> Option<Hit> {
    match code {
        HTMINBUTTON => Some(Hit::Minimize),
        HTMAXBUTTON => Some(Hit::Maximize),
        HTCLOSE => Some(Hit::CloseWindow),
        _ => None,
    }
}

/// The info card's rows for a file: its size and date, then what the photo says about itself.
fn details(p: &Path) -> Vec<(&'static str, String)> {
    use std::os::windows::fs::MetadataExt;
    let mut v = Vec::new();
    if let Ok(md) = std::fs::metadata(p) {
        let mb = md.len() as f64 / 1_048_576.0;
        let size = if mb >= 1.0 {
            format!("{mb:.1} MB")
        } else {
            format!("{} KB", md.len().div_ceil(1024))
        };
        v.push(("File size", size));
        if let Some(t) = crow_win32::clock::from_file_time(md.last_write_time()) {
            let date = String::from_utf16_lossy(&t.date_short());
            let time = String::from_utf16_lossy(&t.time_short());
            v.push(("Modified", format!("{date} {time}")));
        }
    }
    v.extend(crow_win32::photo::details(p));
    v
}

/// The picture's menu, or with a slideshow the slideshow's, as Windows Photo Viewer had it.
fn menu_entries(slides: Option<&slides::Slides>, film: bool, films: bool) -> Vec<menu::Entry> {
    use menu::Entry::{Header, Item, Rich, Separator};
    let item = |id, glyph, label: &str, danger| Item {
        id,
        glyph,
        label: label.into(),
        danger,
    };
    let mark = |id, label: &str, checked| Rich {
        id,
        glyph: '\0',
        picture: None,
        label: label.into(),
        checked,
        enabled: true,
    };
    let Some(s) = slides else {
        let mut v = vec![
            item(MI_COPY, '\u{E8C8}', "Copy\tCtrl+C", false),
            item(MI_COPY_PATH, '\u{E71B}', "Copy path", false),
            item(MI_SHOW, '\u{E838}', "Show in Files", false),
            item(MI_OPEN_WITH, '\u{E7AC}', "Open with…", false),
            Separator,
        ];
        if film {
            v.push(item(MI_PLAY, '\u{E768}', "Play\tEnter", false));
        } else {
            v.push(item(MI_EDIT, '\u{E70F}', "Edit\tE", false));
            v.push(item(MI_PRINT, '\u{E749}', "Print…\tCtrl+P", false));
        }
        v.push(item(MI_SLIDES, '\u{E786}', "Slideshow", false));
        if !film {
            v.push(item(MI_WALLPAPER, '\u{E771}', "Set as wallpaper", false));
        }
        v.extend([
            item(MI_PROPERTIES, '\u{E946}', "Properties\tAlt+Enter", false),
            mark(MI_FILMS, "Show the folder's films", films),
            Separator,
            item(MI_DELETE, '\u{E74D}', "Delete (to Recycle Bin)", true),
        ]);
        return v;
    };
    let mut v = vec![
        match s.paused {
            true => item(MI_PAUSE, '\u{E768}', "Play", false),
            false => item(MI_PAUSE, '\u{E769}', "Pause", false),
        },
        item(MI_NEXT, '\u{E72A}', "Next\tRight", false),
        item(MI_BACK, '\u{E72B}', "Back\tLeft", false),
        Separator,
        mark(MI_SHUFFLE, "Shuffle", s.shuffle),
        mark(MI_LOOP, "Loop", s.looping),
        Separator,
        Header("Slideshow speed".into()),
    ];
    for (i, (name, _)) in slides::SPEEDS.iter().enumerate() {
        v.push(mark(MI_SPEED + i, name, s.speed == i));
    }
    v.push(Separator);
    v.push(item(MI_END, '\u{E711}', "Exit slideshow\tEsc", false));
    v
}

fn create_menu() -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Photos menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(menu::Menu::new(mailbox.clone())?))?;
    Ok((window, class, mailbox))
}

/// The picture or folder asked for, or the Pictures folder.
fn start(arg: Option<&String>) -> PathBuf {
    arg.map(PathBuf::from)
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .or_else(|| files::known_folder(files::Known::Pictures).map(PathBuf::from))
        .unwrap_or_default()
}

fn run(args: &[String], quick: bool) -> crow_win32::Result<()> {
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing; without one, not at all.
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Photos".into(),
        kind: Default::default(),
        width_dips: 1100.0,
        height_dips: 720.0,
        no_redirection_bitmap: false,
    };
    let kept = crow_config::photos::Photos::load();
    let mut model = Model::new()?;
    model.films = kept.films;
    model.smooth = crow_win32::access::animations();
    model.screen = crow_win32::monitor::all()
        .iter()
        .map(|(m, _)| (m.monitor.width() as u32, m.monitor.height() as u32))
        .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
        .unwrap_or(model.screen);
    let asked: Vec<PathBuf> = match args {
        [] => vec![start(None)],
        many => many.iter().map(|a| start(Some(a))).collect(),
    };
    // What is not on a drive of the PC's own is read when the window is there.
    let mut unread = None;
    match asked.iter().all(|p| model::near(p)) {
        true => model.show_listing(model::listing(&asked, model.films)),
        false => {
            model.show_listing(model::at_once(&asked, model.films));
            unread = Some(asked);
        }
    }
    let app = App {
        model,
        surface: None,
        loader: None,
        menu: None,
        events: channel(),
        tracking: false,
        drag: None,
        grabbed: None,
        dragging: false,
        placement: None,
        pointer: (0.0, 0.0),
        slides: slides::Slides::from(&kept),
        kept,
        quick,
        detailed: None,
        stamp: None,
        editor: None,
        asked: 0,
        unread,
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None => crow_ui::place::show(&window, CLASS),
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Renders the window to a PNG, with everything read synchronously.
fn snapshot(out: &str, path: &Path) -> crow_win32::Result<()> {
    let var = |name: &str| std::env::var(name).ok();
    let d = var("CROWSHELL_SNAPSHOT_DPI")
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    // The menu by itself: `picture`, or the slideshow's.
    if let Some(which) = var("CROWSHELL_SNAPSHOT_MENU") {
        let mut s = slides::Slides::default();
        (s.shuffle, s.speed) = (true, 2);
        let slides = (which == "slides").then_some(&s);
        let film = which == "film";
        crow_ui::menu::snapshot_of(out, menu_entries(slides, film, film), None)?;
        println!("photos menu snapshot {out}");
        return Ok(());
    }
    let size = crow_ui::snapshot_size(SNAPSHOT_SIZE);
    let mut m = Model::new()?;
    (m.smooth, m.opaque) = (false, true);
    m.films = var("CROWSHELL_SNAPSHOT_FILMS").is_some();
    m.dpr = d as f32 / 96.0;
    m.open(path);
    m.settle(size);
    for job in m.jobs() {
        let started = std::time::Instant::now();
        let r = loader::decode(&m.renderer, &job);
        println!("{} in {:?}", name_of(&job.path), started.elapsed());
        m.loaded(&job, r);
    }
    for (p, px) in m.thumb_jobs() {
        let t = files::thumbnail(&p.to_string_lossy(), px);
        m.add_thumb(p, t);
    }
    for _ in 1..var("CROWSHELL_SNAPSHOT_PAGE").map_or(1, |p| p.parse().unwrap_or(1)) {
        m.turn_page(1);
    }
    for job in m.jobs() {
        let r = loader::decode(&m.renderer, &job);
        m.loaded(&job, r);
    }
    m.info = var("CROWSHELL_SNAPSHOT_INFO").is_some();
    if let Some(p) = m.current().filter(|_| m.info) {
        m.details = details(p);
    }
    m.settle(size);
    if let Some(z) = var("CROWSHELL_SNAPSHOT_ZOOM").and_then(|z| z.parse::<f32>().ok()) {
        m.zoom_to(z, None, size);
        for job in m.jobs() {
            let r = loader::decode(&m.renderer, &job);
            m.loaded(&job, r);
        }
    }
    m.hover = Some(Hit::Stage);
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    let mut editor = None;
    if let (Some(wish), Some(p)) = (var("CROWSHELL_SNAPSHOT_EDIT"), m.current()) {
        let path = p.to_string_lossy();
        let small = m.renderer.decode_photo(&path, editor::SMALL, 0)?;
        let mut e = Editor::new(&m.renderer, p, small.full, small.pixels, 0)?;
        if wish != "1" {
            e.edit.angle = 6.5;
            e.edit.crop.l = 0.2;
            e.edit.crop.b = 0.9;
            e.edit.saturation = 0.4;
            e.edit.contrast = 0.2;
        }
        if wish == "ask" {
            e.leave();
        }
        editor = Some(e);
        m.editing = true;
    }
    m.renderer
        .snapshot(w, h, d, out, |c| draw(c, &m, &mut editor, size))?;
    println!("photos snapshot {out}: {} pictures", m.pics.len());
    Ok(())
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--snapshot") => match args.get(1) {
            Some(out) => snapshot(out, &start(args.get(2))),
            None => {
                eprintln!("usage: crowshell-photos --snapshot out.png [picture]");
                return ExitCode::from(2);
            }
        },
        Some("--quick") => run(&args[1..], true),
        _ => run(&args, false),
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
