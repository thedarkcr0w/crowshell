//! The Run window (Win+R, `run.box`): a line to type a program, folder, document or address
//! in, with what was run before and what fits the letters typed so far under it. Up and Down
//! go through them, Tab takes the first; Ctrl+Shift+Enter runs as an administrator, Alt+B
//! browses (Windows' Run window has the same).
//!
//! Its own window and handler; the dock posts [`SHOW`] with the place in the [`Mailbox`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};

use crow_render::{Canvas, Color, LayeredSurface, Rect, Renderer};
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{self, Cx, Kind, Ui};
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi, files, filesapp, shell};

use crate::place::Spot;
use crate::theme::*;

pub const SHOW: u32 = WM_APP + 190;
const FRAME: u32 = WM_APP + 191;
/// To the dock: the window closed, and can go.
pub const CLOSED: u32 = WM_APP + 193;
/// The programs' names were read, or a file was chosen.
const READY: u32 = WM_APP + 192;
/// What was typed runs, or doesn't.
const RAN: u32 = WM_APP + 194;

pub type Mailbox = Rc<RefCell<Option<Spot>>>;

const W: f32 = 430.0;
const PAD: f32 = 18.0;
const M: f32 = 22.0;
const RADIUS: f32 = 18.0;
const TOP: f32 = 78.0;
const FIELD_H: f32 = 36.0;
const LINE: f32 = 28.0;
const BUTTON_H: f32 = 32.0;
/// How many suggestions there are at most, and lines of history kept.
const SHOWN: usize = 6;
const KEPT: usize = 30;

/// Runs what was typed: a CrowShell window, an address or path, or a program and what it is
/// told. It may take long (see [`crate::opening`]).
fn run(text: &str) -> crow_win32::Result<()> {
    let q = crow_win32::startup::expand_env(text.trim());
    if q.is_empty() {
        return Ok(());
    }
    let unquoted = q.trim_matches('"');
    if q.contains("://") || q.to_lowercase().starts_with("shell:") || Path::new(unquoted).exists() {
        return shell::open(unquoted);
    }
    let (program, args) = crow_win32::installed::split_command(&q);
    shell::run(&program, &args)
}

fn run_as_admin(text: &str) -> crow_win32::Result<()> {
    let q = crow_win32::startup::expand_env(text.trim());
    let (program, args) = crow_win32::installed::split_command(&q);
    shell::run_as(&program, &args)
}

/// Runs what was typed elsewhere, without waiting for it.
pub fn run_later(text: &str) -> crow_win32::Result<()> {
    let t = text.to_string();
    crate::opening::later(text, move || run(&t))
}

fn history_file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("run-history.txt"),
    )
}

/// Ours, then what was run in Windows' own Run box and is not in ours.
fn load_history() -> Vec<String> {
    let text = history_file().and_then(|f| std::fs::read_to_string(f).ok());
    let mut v: Vec<String> = text
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(KEPT)
        .map(String::from)
        .collect();
    for w in windows_history() {
        if !v.iter().any(|h| h.eq_ignore_ascii_case(&w)) {
            v.push(w);
        }
    }
    v.truncate(KEPT);
    v
}

/// Where Explorer keeps what was typed in its Run box.
const RUN_MRU: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\RunMRU";

/// What was run in Windows' own Run box, newest first, so that what was typed there for years
/// is there in this one too. Only read: Windows' list stays as it is.
fn windows_history() -> Vec<String> {
    use crow_win32::registry::{self, Key, Root};
    let Ok(values) = registry::values(&Key::new(Root::CurrentUser, RUN_MRU)) else {
        return Vec::new();
    };
    let pairs: Vec<(String, String)> = values
        .into_iter()
        .filter_map(|v| Some((v.name.clone(), v.texts().into_iter().next()?)))
        .collect();
    from_mru(&pairs)
}

/// The commands of a `RunMRU` key's values: `MRUList` gives the order by their names ("dba"),
/// each ends in `\1`.
fn from_mru(values: &[(String, String)]) -> Vec<String> {
    let Some((_, order)) = values
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("MRUList"))
    else {
        return Vec::new();
    };
    let mut v: Vec<String> = Vec::new();
    for c in order.chars() {
        let Some((_, text)) = values
            .iter()
            .find(|(n, _)| n.len() == c.len_utf8() && n.starts_with(c))
        else {
            continue;
        };
        let text = text.strip_suffix("\\1").unwrap_or(text).trim();
        if !text.is_empty() && !v.iter().any(|h| h.eq_ignore_ascii_case(text)) {
            v.push(text.to_string());
        }
    }
    v.truncate(KEPT);
    v
}

/// `text` becomes the newest line of the history.
fn remember(history: &mut Vec<String>, text: &str) {
    let text = text.trim();
    history.retain(|h| !h.eq_ignore_ascii_case(text));
    history.insert(0, text.to_string());
    history.truncate(KEPT);
}

fn starts_with(s: &str, with: &str) -> bool {
    s.get(..with.len())
        .is_some_and(|a| a.eq_ignore_ascii_case(with))
}

/// What fits what is typed: lines of the history, files of the folder that is typed, programs.
fn suggest(text: &str, history: &[String], programs: &[String]) -> Vec<String> {
    let t = text.trim_start();
    let mut v: Vec<String> = history
        .iter()
        .filter(|h| starts_with(h, t) && h.as_str() != t)
        .cloned()
        .collect();
    if t.is_empty() {
        v.truncate(SHOWN);
        return v;
    }
    if let Some(i) = t.rfind(['\\', '/']) {
        let expanded = crow_win32::startup::expand_env(&t[..=i]);
        v.extend(files_in(&expanded, &t[..=i], &t[i + 1..]));
    } else {
        let fits = programs.iter().filter(|p| starts_with(p, t));
        v.extend(fits.take(SHOWN).cloned());
    }
    let mut seen: Vec<String> = Vec::new();
    v.retain(|s| {
        let new = !seen.contains(&s.to_lowercase());
        seen.push(s.to_lowercase());
        new
    });
    v.truncate(SHOWN);
    v
}

/// What begins with `with` in the folder `dir`, which was typed as `typed`.
fn files_in(dir: &str, typed: &str, with: &str) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    // A drive that keeps the dock waiting is not asked.
    if !files::is_on_fixed_drive(dir) {
        return Vec::new();
    }
    let mut v: Vec<(bool, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let m = e.metadata().ok().filter(|_| starts_with(&name, with))?;
            (m.file_attributes() & 0x6 == 0).then_some((!m.is_dir(), name))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| files::natural(&a.1, &b.1)));
    v.into_iter()
        .take(SHOWN)
        .map(|(file, n)| {
            if file {
                format!("{typed}{n}")
            } else {
                format!("{typed}{n}\\")
            }
        })
        .collect()
}

/// The programs on the path, without ".exe".
fn programs() -> Vec<String> {
    let path = std::env::var("PATH").unwrap_or_default();
    let mut v: Vec<String> = std::env::split_paths(&path)
        .filter(|d| files::is_on_fixed_drive(&d.to_string_lossy()))
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            let ext = n.rsplit_once('.')?.1;
            match ext {
                "exe" => Some(n.trim_end_matches(".exe").to_string()),
                "msc" | "cpl" => Some(n),
                _ => None,
            }
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Id {
    Field,
    Line(usize),
    Ok,
    Admin,
    Browse,
}

enum Found {
    Programs(Vec<String>),
    File(PathBuf),
}

pub struct RunBox {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    mailbox: Mailbox,
    dock: Option<Win>,
    renderer: Renderer,
    st: kit::Styles,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    spot: Option<Spot>,
    rect: Option<PxRect>,
    field: Field,
    history: Vec<String>,
    programs: Vec<String>,
    /// The lines under the field, and the one whose text is in it.
    lines: Vec<String>,
    at: Option<usize>,
    /// What was typed, before a line was taken.
    typed: String,
    error: Option<String>,
    hover: Option<Id>,
    hits: Vec<(Rect, Id)>,
    found: Option<Receiver<Found>>,
    /// What is being run, and what Windows said about it.
    running: Option<(String, Receiver<crow_win32::Result<()>>)>,
    /// A file is being chosen: the window stays.
    choosing: bool,
    visible: bool,
    frame_pending: bool,
}

impl RunBox {
    /// `dock` is told when the window closes.
    pub fn new(mailbox: Mailbox, dock: Option<Win>) -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        Ok(Self {
            halves: Halves::default(),
            st: kit::Styles::new(&renderer)?,
            renderer,
            mailbox,
            dock,
            surface: None,
            appear: Default::default(),
            spot: None,
            rect: None,
            field: Field::default(),
            history: Vec::new(),
            programs: Vec::new(),
            lines: Vec::new(),
            at: None,
            typed: String::new(),
            error: None,
            hover: None,
            hits: Vec::new(),
            found: None,
            running: None,
            choosing: false,
            visible: false,
            frame_pending: false,
        })
    }

    fn height(&self) -> f32 {
        let list = if self.lines.is_empty() {
            0.0
        } else {
            self.lines.len() as f32 * LINE + 8.0
        };
        TOP + FIELD_H + list + 16.0 + BUTTON_H + PAD
    }

    fn show(&mut self, win: Win) {
        let Some(spot) = self.mailbox.borrow_mut().take() else {
            return;
        };
        if self.visible {
            self.hide(win);
            return;
        }
        self.spot = Some(spot);
        self.history = load_history();
        self.error = None;
        self.hover = None;
        self.field = Field::with(self.history.first().map_or("", String::as_str));
        self.field.select_all();
        self.typed.clear();
        self.lines.clear();
        self.at = None;
        let (tx, rx) = channel();
        self.found = Some(rx);
        let started = std::thread::Builder::new()
            .name("run-programs".into())
            .spawn(move || {
                let _ = tx.send(Found::Programs(programs()));
                win.post(READY, 0, 0);
            });
        if let Err(e) = started {
            eprintln!("run: {e}");
        }
        self.visible = true;
        self.place(win);
        self.appear.begin(win, spot.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("run: activation refused");
        }
    }

    fn place(&mut self, win: Win) {
        let Some(spot) = self.spot else { return };
        let d = spot.fit(win, W, self.height());
        let w = dpi::to_px(W + 2.0 * M, d);
        let h = dpi::to_px(self.height() + 2.0 * M, d);
        self.rect = Some(spot.window(w, h, dpi::to_px(M, d)));
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.programs = Vec::new();
            self.found = None;
            if let Some(d) = self.dock {
                d.post(CLOSED, 0, 0);
            }
        }
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        self.place(win);
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = self.renderer.clone();
        let drawn = surface.draw(&r, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = drawn {
            eprintln!("run: draw failed: {e}");
        }
    }

    fn draw(&mut self, c: &mut Canvas<'_>) {
        let p = Rect::new(M, M, W, self.height());
        c.shadow(p, RADIUS, 8.0, 24.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 60.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        self.hits.clear();
        let mut hits = core::mem::take(&mut self.hits);
        let mut ui = Ui::new(c, &self.renderer, &self.st, self.hover, &mut hits);
        let x = p.x + PAD;
        let w = p.w - 2.0 * PAD;
        ui.glyph(
            '\u{E756}',
            &self.st.glyph_big,
            Rect::new(x, p.y + 16.0, 34.0, 44.0),
            ACCENT,
        );
        let t = Rect::new(x + 46.0, p.y + 14.0, w - 46.0, 26.0);
        ui.text("Run", &self.st.title, t, TEXT);
        let (sub, color) = match &self.error {
            Some(e) => (e.as_str(), RED),
            None => ("A program, folder, document or address", MUTED),
        };
        let t = Rect::new(x + 46.0, p.y + 40.0, w - 46.0, 20.0);
        ui.text(sub, &self.st.small, t, color);

        let mut y = p.y + TOP;
        let r = Rect::new(x, y, w, FIELD_H);
        self.field
            .draw(&mut ui, r, Id::Field, true, None, "Type here");
        y += FIELD_H;
        if !self.lines.is_empty() {
            y += 8.0;
            for (i, l) in self.lines.iter().enumerate() {
                let r = Rect::new(x, y, w, LINE);
                ui.hit(r, Id::Line(i));
                if ui.hot(Id::Line(i)) || self.at == Some(i) {
                    ui.c.fill_round_rect(r, 7.0, CARD_HOVER);
                }
                let t = Rect::new(r.x + 10.0, r.y, r.w - 20.0, r.h);
                ui.text(l, &self.st.body, t, TEXT);
                y += LINE;
            }
        }
        let y = p.bottom() - PAD - BUTTON_H;
        let empty = self.field.text.trim().is_empty();
        let kind = |k| if empty { Kind::Off } else { k };
        ui.buttons_right(
            p.right() - PAD,
            y,
            BUTTON_H,
            &[
                kit::button(None, "Browse…", Id::Browse, Kind::Normal),
                kit::button(None, "As administrator", Id::Admin, kind(Kind::Normal)),
                kit::button(None, "Run", Id::Ok, kind(Kind::Primary)),
            ],
        );
        self.hits = hits;
    }

    fn retyped(&mut self, win: Win) {
        self.error = None;
        self.at = None;
        self.typed = self.field.text.clone();
        self.lines = suggest(&self.typed, &self.history, &self.programs);
        self.request_frame(win);
    }

    /// Puts another of the lines into the field.
    fn step(&mut self, win: Win, down: bool) {
        if self.lines.is_empty() {
            self.lines = suggest("", &self.history, &self.programs);
            if self.lines.is_empty() {
                return;
            }
        }
        let n = self.lines.len();
        self.at = match (self.at, down) {
            (None, true) => Some(0),
            (None, false) => Some(n - 1),
            (Some(i), true) if i + 1 < n => Some(i + 1),
            (Some(i), false) if i > 0 => Some(i - 1),
            _ => None,
        };
        let text = self.at.map_or(&self.typed, |i| &self.lines[i]).clone();
        self.field.set(&text);
        self.request_frame(win);
    }

    fn go(&mut self, win: Win, admin: bool) {
        let text = self.field.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.running.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let t = text.clone();
        let started = std::thread::Builder::new()
            .name("run".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let r = if admin { run_as_admin(&t) } else { run(&t) };
                if let Err(unheard) = tx.send(r)
                    && let Err(e) = unheard.0
                {
                    crate::failed(&t, &e); // the window is gone already
                }
                win.post(RAN, 0, 0);
            });
        match started {
            Ok(_) => self.running = Some((text, rx)),
            Err(e) => eprintln!("run: {e}"),
        }
    }

    /// What was typed runs, or Windows can't find it.
    fn ran(&mut self, win: Win) {
        let Some((text, r)) = self.running.take() else {
            return;
        };
        match r.try_recv() {
            Ok(Ok(())) => {
                remember(&mut self.history, &text);
                let lines = self.history.join("\n") + "\n";
                if let Some(f) = history_file()
                    && let Err(e) = std::fs::write(&f, lines)
                {
                    eprintln!("run: history not saved: {e}");
                }
                self.hide(win);
            }
            Ok(Err(e)) => {
                self.error = Some(match e.message() {
                    m if m.is_empty() => format!("Windows can't find \u{201C}{text}\u{201D}"),
                    m => m,
                });
                self.request_frame(win);
            }
            Err(_) => {}
        }
    }

    /// Lets the user choose a file, in Files.
    fn browse(&mut self, win: Win) {
        let (tx, rx) = channel();
        self.found = Some(rx);
        self.choosing = true;
        let started = std::thread::Builder::new()
            .name("run-browse".into())
            .spawn(move || {
                let what = filesapp::Picker {
                    what: filesapp::Pick::File,
                    ..Default::default()
                };
                let file = filesapp::pick(&what)
                    .ok()
                    .and_then(|v| v.into_iter().next());
                if let Some(f) = file {
                    let _ = tx.send(Found::File(f));
                }
                win.post(READY, 0, 0);
            });
        if let Err(e) = started {
            eprintln!("run: {e}");
            self.choosing = false;
        }
    }

    fn take(&mut self, win: Win) {
        let found: Vec<Found> = match &self.found {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        let back = core::mem::take(&mut self.choosing);
        for f in found {
            match f {
                Found::Programs(p) => {
                    self.programs = p;
                    self.choosing = back; // a file is still being chosen
                }
                Found::File(f) => {
                    let p = f.display().to_string();
                    let text = if p.contains(' ') {
                        format!("\"{p}\"")
                    } else {
                        p
                    };
                    self.field.set(&text);
                    self.lines.clear();
                }
            }
        }
        if back && !self.choosing && self.visible {
            win.show_and_activate();
        }
        self.request_frame(win);
    }

    fn find(&self, win: Win, m: &Msg) -> (Option<Id>, (f32, f32)) {
        let (x, y) = m.point();
        let d = win.dpi();
        let at = (dpi::to_dips(x, d), dpi::to_dips(y, d));
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains(at.0, at.1));
        (hit.map(|h| h.1), at)
    }
}

impl WindowHandler for RunBox {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => self.hide(win),
            SHOW => self.show(win),
            FRAME => self.render(win),
            READY => self.take(win),
            RAN => self.ran(win),
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
            }
            WM_PAINT => win.paint(|| ()),
            WM_ACTIVATE => {
                // While something is started it stays: it has an error to show, or a line of
                // history to keep.
                let busy = self.choosing || self.running.is_some();
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE && !busy {
                    self.hide(win);
                }
                return None;
            }
            WM_CHAR => {
                let Some(c) = char::from_u32(m.wparam as u32) else {
                    return Some(0);
                };
                match self.field.char(c, Some(win)) {
                    Typed::Changed => self.retyped(win),
                    Typed::Yes => self.request_frame(win),
                    Typed::No => {}
                }
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
                if k == VK_RETURN.0 {
                    self.go(win, ctrl && shift);
                } else if k == VK_ESCAPE.0 {
                    self.hide(win);
                } else if k == VK_DOWN.0 || k == VK_UP.0 {
                    self.step(win, k == VK_DOWN.0);
                } else if k == VK_TAB.0 {
                    if let Some(l) = self.lines.first().cloned() {
                        self.field.set(&l);
                        self.retyped(win);
                    }
                } else {
                    match self.field.key(k, ctrl, shift) {
                        Typed::Changed => self.retyped(win),
                        Typed::Yes => self.request_frame(win),
                        Typed::No => return None,
                    }
                }
            }
            // Alt+B: Browse…, and no beep for the letter.
            WM_SYSKEYDOWN if m.vkey() == 0x42 && !self.choosing && !m.repeated() => {
                self.browse(win)
            }
            WM_SYSCHAR if matches!(m.wparam, 0x42 | 0x62) => {}
            WM_MOUSEMOVE => {
                let (id, _) = self.find(win, &m);
                if id != self.hover {
                    self.hover = id;
                    self.request_frame(win);
                }
            }
            WM_LBUTTONDOWN => {
                let (id, at) = self.find(win, &m);
                if id == Some(Id::Field) {
                    let cx = Cx {
                        win: Some(win),
                        r: &self.renderer,
                        st: &self.st,
                        at,
                        size: (W, self.height()),
                    };
                    self.field.click(&cx, key_down(VK_SHIFT));
                    self.request_frame(win);
                }
            }
            WM_LBUTTONUP => match self.find(win, &m).0 {
                Some(Id::Ok) => self.go(win, false),
                Some(Id::Admin) => self.go(win, true),
                Some(Id::Browse) => self.browse(win),
                Some(Id::Line(i)) => {
                    if let Some(l) = self.lines.get(i).cloned() {
                        self.field.set(&l);
                        self.go(win, false);
                    }
                }
                Some(Id::Field) | None => {}
            },
            _ => return None,
        }
        Some(0)
    }
}

/// Renders the window with something typed, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut b = RunBox::new(Default::default(), None)?;
    b.field = Field::with("note");
    b.lines = vec!["notepad".into(), "notepad C:\\Windows\\win.ini".into()];
    b.at = Some(0);
    b.hover = Some(Id::Ok);
    let d = crate::snapshot_dpi();
    let w = dpi::to_px(W + 2.0 * M, d) as u32;
    let h = dpi::to_px(b.height() + 2.0 * M, d) as u32;
    let r = Renderer::new()?;
    r.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        b.draw(c);
    })?;
    println!("run snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_are_the_past_then_programs() {
        let h = ["notepad a.txt".to_string(), "cmd".to_string()];
        let p = [
            "cmd".to_string(),
            "notepad".to_string(),
            "notes".to_string(),
        ];
        assert_eq!(suggest("", &h, &p), ["notepad a.txt", "cmd"]);
        assert_eq!(
            suggest("NOTE", &h, &p),
            ["notepad a.txt", "notepad", "notes"]
        );
        // What is typed in full is not suggested again.
        assert_eq!(suggest("cmd", &h, &p), ["cmd"]);
        assert!(suggest("zzz", &h, &p).is_empty());
    }

    #[test]
    fn windows_run_box_is_read_in_its_order() {
        let v = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
            from_mru(&pairs)
        };
        let mru = [
            ("a", "notepad\\1"),
            ("b", "cmd /k dir\\1"),
            ("c", "  \\1"),
            ("d", "NOTEPAD\\1"),
            ("MRUList", "dbcaz"),
        ];
        // Newest first, the empty one and a letter with no value left out, once each.
        assert_eq!(v(&mru), ["NOTEPAD", "cmd /k dir"]);
        // No order: nothing, rather than a guess.
        assert!(v(&[("a", "notepad\\1")]).is_empty());
        assert!(v(&[]).is_empty());
        // Without the ending Windows writes, as it is.
        assert_eq!(v(&[("a", "calc"), ("MRUList", "a")]), ["calc"]);
    }

    #[test]
    fn the_newest_is_first_and_once() {
        let mut h = vec!["a".to_string(), "b".to_string()];
        remember(&mut h, " B ");
        assert_eq!(h, ["B", "a"]);
        for i in 0..50 {
            remember(&mut h, &i.to_string());
        }
        assert_eq!(h.len(), KEPT);
    }
}
