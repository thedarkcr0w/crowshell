//! The tabs and their panes, and what runs in them.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crow_config::terminal::{Scheme, Terminal};
use crow_render::{
    Align, MonoFont, Rect, Renderer, TextStyle, WEIGHT_BOLD, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::{FONT, FONT_ICONS};
use crow_ui::kit;
use crow_win32::Win;
use crow_win32::pty::{self, Command, Handed, Pty};

use crate::find::At;
use crate::over::{Over, OverHit};
use crate::panes::{self, Divider, Node};
use crate::profiles::{self, Profile};
use crate::session;
use crate::vt::{Colors, Progress, Rgb, Term};
use crate::{BTN, CAP_H, CAP_W, DRAG_ROOM, MSG_PTY, PAD, TAB_H, TAB_MIN_W, TAB_W, utf16};

/// How long a new tab waits for its folder to answer (one on a share that is gone keeps whoever
/// asks waiting 20 s and more): long enough for a share that is there to say so.
const PATIENCE: Duration = Duration::from_secs(2);

/// Whether `f` is a folder: on the PC's own drives at once, elsewhere on a thread, waited for
/// `patience` at most (`None`: no answer by then).
fn is_folder(f: &str, patience: Duration) -> Option<bool> {
    are_folders(&[f.to_string()], patience).remove(f).flatten()
}

/// The same of several, asked all at once and waited for together: `patience` in all, not
/// each (tabs coming back at the start, each in a folder on a share that is gone).
fn are_folders(all: &[String], patience: Duration) -> HashMap<String, Option<bool>> {
    let end = Instant::now() + patience;
    let is_dir = |f: &str| std::path::Path::new(f).is_dir();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut out = HashMap::new();
    let mut asked = 0;
    for f in all {
        if out.contains_key(f) {
            continue;
        }
        if crow_win32::files::is_on_fixed_drive(f) {
            out.insert(f.clone(), Some(is_dir(f)));
            continue;
        }
        out.insert(f.clone(), None);
        let (tx, f) = (tx.clone(), f.clone());
        let spawned = std::thread::Builder::new()
            .name("folder".into())
            .spawn(move || {
                let there = is_dir(&f);
                let _ = tx.send((f, there));
            });
        asked += usize::from(spawned.is_ok());
    }
    while asked > 0 {
        let left = end.saturating_duration_since(Instant::now());
        let Ok((f, there)) = rx.recv_timeout(left) else {
            break;
        };
        out.insert(f, Some(there));
        asked -= 1;
    }
    out
}

/// A program in the middle of a frame (synchronized output) is waited for so long.
pub const SYNC_MS: u64 = 150;

/// What is selected: cells by line number and column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Select {
    pub from: At,
    pub to: At,
    /// A rectangle (Alt).
    pub block: bool,
}

impl Select {
    /// The columns of line `n` that are selected (`cols`: how many it has).
    pub fn of_line(&self, n: usize, cols: usize) -> Option<(usize, usize)> {
        let (a, b) = if self.from <= self.to {
            (self.from, self.to)
        } else {
            (self.to, self.from)
        };
        if n < a.0 || n > b.0 {
            return None;
        }
        Some(if self.block {
            (a.1.min(b.1), a.1.max(b.1) + 1)
        } else {
            (
                if n == a.0 { a.1 } else { 0 },
                if n == b.0 { b.1 + 1 } else { cols },
            )
        })
    }
}

/// One font in one size.
pub struct Fonts {
    pub family: String,
    pub size: f32,
    /// For characters that need no laying out: normal, bold, italic, both; `None` when the
    /// font could not be opened.
    pub runs: [Option<MonoFont>; 4],
    pub mono: TextStyle,
    pub bold: TextStyle,
    /// For symbols wider than the one column they get.
    pub small: TextStyle,
    /// Whether a symbol is such a one (measured once).
    pub oversize: std::cell::RefCell<std::collections::HashMap<char, bool>>,
    pub cell_w: f32,
    pub cell_h: f32,
}

impl Fonts {
    fn new(r: &Renderer, family: &str, size: f32) -> crow_render::Result<Self> {
        let usual = ["Cascadia Mono", "Consolas"];
        let wanted = [family].into_iter().filter(|f| !f.is_empty());
        let mut last = crow_win32::Error::empty();
        for family in wanted.chain(usual) {
            let style = |w| r.text_style(family, size, w, Align::Leading)?.untrimmed();
            let (mono, bold) = (style(WEIGHT_NORMAL)?, style(WEIGHT_BOLD)?);
            let cell_w = (r.measure(&utf16(&"M".repeat(40)), &mono) / 40.0).max(1.0);
            let font =
                |weight, italic, style| r.mono_font(family, size, (weight, italic), style, cell_w);
            let first = match font(WEIGHT_NORMAL, false, &mono) {
                Ok(f) => f,
                // There is no such font.
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            let cell_h = r.measure_height(&utf16("Mg"), &mono, 1000.0).max(size) + 2.0;
            return Ok(Self {
                runs: [
                    Some(first),
                    font(WEIGHT_BOLD, false, &bold).ok(),
                    font(WEIGHT_NORMAL, true, &mono).ok(),
                    font(WEIGHT_BOLD, true, &bold).ok(),
                ],
                small: r
                    .text_style(family, size * 0.58, WEIGHT_NORMAL, Align::Center)?
                    .untrimmed()?,
                family: family.into(),
                size,
                mono,
                bold,
                oversize: Default::default(),
                cell_w,
                cell_h,
            });
        }
        Err(last)
    }
}

/// The background of a pane, and its cursor.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    /// CrowShell's own colors, on dark glass.
    pub own: bool,
    pub bg: Rgb,
    /// How solid the background is.
    pub alpha: f32,
    pub cursor: Rgb,
}

pub struct Pane {
    pub id: usize,
    /// Which of the profiles; none for what was handed over to us.
    pub profile: Option<usize>,
    /// What to call it when its program doesn't say.
    pub name: String,
    /// The command line, when it isn't the profile's.
    pub command: Option<String>,
    /// Where it was started.
    pub folder: Option<String>,
    pub term: Term,
    pub pty: Option<Pty>,
    /// Lines scrolled back from the live screen.
    pub offset: usize,
    pub exited: bool,
    /// It goes when its program ends, as console windows do.
    pub passing: bool,
    pub selection: Option<Select>,
    /// The selection is made with the keyboard (mark mode): its end moves with the arrows.
    pub marking: bool,
    pub look: Look,
    pub fonts: Rc<Fonts>,
    /// The bell rang.
    pub flash: Option<Instant>,
    /// Since when the program is in the middle of a frame.
    pub sync: Option<Instant>,
}

impl Pane {
    pub fn title(&self) -> String {
        let name = || self.name.clone();
        let t = self.term.title.as_deref().unwrap_or("").trim();
        if t.is_empty() {
            return name();
        }
        let t = t.strip_prefix("Administrator: ").unwrap_or(t);
        // Shells put their executable's full path in the title ("C:\Windows\system32\
        // cmd.exe - ping"): show the program's name and what it runs.
        let lower = t.to_ascii_lowercase();
        let Some(end) = lower.find(".exe") else {
            return t.to_string();
        };
        let start = t[..end].rfind(['\\', '/']).map_or(0, |i| i + 1);
        let program = &t[start..end];
        let name = match program.to_ascii_lowercase().as_str() {
            "cmd" => "Command Prompt",
            "pwsh" => "PowerShell",
            "powershell" => "Windows PowerShell",
            _ => program,
        };
        let rest = t[end + 4..].trim_start_matches([' ', '-', '"']).trim();
        if rest.is_empty() {
            name.to_string()
        } else {
            format!("{name}: {rest}")
        }
    }

    /// The folder the program is in, as far as it says so.
    pub fn now_in(&self) -> Option<String> {
        self.term.folder.clone().or_else(|| self.folder.clone())
    }

    /// The text that is selected.
    pub fn selected(&self) -> Option<String> {
        let s = self.selection?;
        let t = match s.block {
            true => self.term.block(s.from, s.to),
            false => self.term.text(s.from, s.to),
        };
        (!t.is_empty()).then_some(t)
    }

    /// Scrolls the view by so many lines (up is positive); whether it moved.
    pub fn scroll(&mut self, lines: isize) -> bool {
        let before = self.offset;
        self.offset = self
            .offset
            .saturating_add_signed(lines)
            .min(self.term.back());
        self.offset != before
    }

    /// Shows line `n`, in the middle if it isn't seen.
    pub fn show_line(&mut self, n: usize) {
        let rows = self.term.size().1;
        let first = self.term.screen_line().saturating_sub(self.offset);
        if n >= first && n < first + rows {
            return;
        }
        let top = n.saturating_sub(rows / 2);
        self.offset = self
            .term
            .screen_line()
            .saturating_sub(top)
            .min(self.term.back());
    }

    /// Sends input to the program; returns whether that changes what is shown (the view was
    /// scrolled back, or something was selected).
    pub fn send(&mut self, bytes: &[u8]) -> bool {
        let shown = self.selection.take().is_some() | (std::mem::take(&mut self.offset) > 0);
        self.tell(bytes);
        shown
    }

    /// Sends what isn't typed (mouse, focus).
    pub fn tell(&self, bytes: &[u8]) {
        if let Some(p) = &self.pty
            && !self.exited
        {
            p.write(bytes);
        }
    }

    /// Takes what the program wrote into the screen, and answers what it asks.
    fn read(&mut self) -> bool {
        let Some(pty) = &self.pty else {
            return false;
        };
        let out = pty.take_output();
        if out.is_empty() {
            return false;
        }
        // For finding out why a program looks wrong: everything it sent, as it was sent.
        if let Some(log) = std::env::var_os("CROWSHELL_TERMINAL_LOG") {
            use std::io::Write;
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log);
            if let Ok(mut f) = file {
                let _ = f.write_all(&out);
            }
        }
        self.term.feed(&out);
        let replies = self.term.take_responses();
        if !replies.is_empty() {
            pty.write(&replies);
        }
        let scrolled = self.term.take_scrolled();
        if self.offset > 0 {
            self.offset = (self.offset + scrolled).min(self.term.back());
        }
        if std::mem::take(&mut self.term.bell) {
            self.flash = Some(Instant::now());
        }
        true
    }

    /// Fits it into a place; whether that changed its size.
    fn fit(&mut self, place: Rect) -> bool {
        let (cols, rows) = grid_size(place, &self.fonts);
        if (cols, rows) == self.term.size() {
            return false;
        }
        // What was written for the size before.
        self.read();
        if let Some(p) = &self.pty {
            p.resize(cols as u16, rows as u16);
            self.term.settling = !p.handed();
        }
        self.term.resize(cols, rows);
        self.term.take_scrolled();
        self.offset = self.offset.min(self.term.back());
        self.selection = None;
        true
    }
}

pub struct Tab {
    pub root: Node,
    /// The pane that is typed into.
    pub active: usize,
    /// That one fills the tab.
    pub zoomed: bool,
    /// What the user called it.
    pub name: Option<String>,
    pub color: Option<Rgb>,
    /// Output arrived while another tab was shown.
    pub activity: bool,
    pub panes: Vec<Pane>,
}

impl Tab {
    pub fn pane(&self) -> &Pane {
        let p = self.panes.iter().find(|p| p.id == self.active);
        p.unwrap_or(&self.panes[0])
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        let i = self.panes.iter().position(|p| p.id == self.active);
        &mut self.panes[i.unwrap_or(0)]
    }

    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.pane().title())
    }

    /// Where its panes are, those that are seen.
    pub fn places(&self, area: Rect) -> Vec<(usize, Rect)> {
        if self.zoomed {
            return vec![(self.active, area)];
        }
        self.root.places(area)
    }

    /// The most that is going on in it.
    pub fn progress(&self) -> Progress {
        let mut all = self.panes.iter().map(|p| p.term.progress);
        all.find(|p| *p != Progress::None).unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Tab(usize),
    Close(usize),
    New,
    Profiles,
    /// A pane.
    Grid(usize),
    /// Between panes: they are beside each other.
    Divider(bool),
    /// The bar on the right of a pane that is scrolled back: dragged, it scrolls.
    Bar(usize),
    /// The chip that says how far a pane is scrolled back: clicked, it goes back to now.
    Back(usize),
    Over(OverHit),
    /// The window's own caption buttons (the title bar is ours).
    Minimize,
    Maximize,
    CloseWindow,
}

/// What a program's output changed on the window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    Nothing,
    /// Only this part of the window.
    Part(Rect),
    All,
    /// Something, which is not to be shown yet.
    Later,
    /// The program ended, and its pane goes with it.
    Gone,
}

/// What to run in a new pane.
pub enum What {
    Profile(usize),
    /// A command line, and what to call it.
    Line(String, String),
    Handed(Handed),
}

pub struct Model {
    pub renderer: Renderer,
    pub cfg: Terminal,
    /// The text is so much larger than set.
    pub zoom: f32,
    fonts: Vec<Rc<Fonts>>,
    pub ui: TextStyle,
    pub ui_bold: TextStyle,
    pub glyph: TextStyle,
    pub glyph_small: TextStyle,
    pub styles: kit::Styles,
    found: Vec<Profile>,
    pub profiles: Vec<Profile>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: usize,
    /// The window's, in DIPs.
    pub size: (f32, f32),
    pub focused: bool,
    pub hover: Option<Hit>,
    /// The link under the mouse, with Ctrl down: pane, first and last cell.
    pub link: Option<(usize, At, At)>,
    pub opaque: bool,
    /// The window is maximized (the caption shows Restore).
    pub maximized: bool,
    pub fullscreen: bool,
    /// It slides down from the top of the screen.
    pub quake: bool,
    pub snapshot: Option<String>,
    pub cwd: Option<String>,
    pub last_title: String,
    /// Device pixels per DIP of the target being drawn.
    pub scale: f32,
    /// The cursor is in its dark half.
    pub dark: bool,
    pub over: Over,
    /// Where things are in what lies over the window.
    pub hits: Vec<(Rect, OverHit)>,
    /// Folders known to be there or not (`None`: no answer), while tabs come back.
    known: Option<HashMap<String, Option<bool>>>,
}

/// Where a pane's text begins.
/// The bar that shows how far a pane in `place` is scrolled back.
pub fn scroll_track(place: Rect) -> Rect {
    Rect::new(place.right() - 8.0, place.y + 8.0, 3.0, place.h - 16.0)
}

/// The chip that says so ("120 lines back").
pub fn back_chip(place: Rect) -> Rect {
    Rect::new(place.right() - 190.0, place.bottom() - 40.0, 170.0, 28.0)
}

/// The part of the bar that is seen, of `back` lines of scrollback and a screen of `view`,
/// scrolled back by `offset`: its top and height.
pub fn thumb(track: Rect, back: usize, view: usize, offset: usize) -> (f32, f32) {
    let (back, view) = (back as f32, view as f32);
    let first = back - (offset as f32).min(back);
    let h = (track.h * view / (back + view)).max(24.0).min(track.h);
    (track.y + (track.h - h) * first / back.max(1.0), h)
}

/// How far back to scroll so that the middle of the seen part of the bar is at `y`.
pub fn offset_at(track: Rect, back: usize, view: usize, y: f32) -> usize {
    let (_, h) = thumb(track, back, view, 0);
    let room = track.h - h;
    if room <= 0.0 {
        return 0;
    }
    let part = ((y - h / 2.0 - track.y) / room).clamp(0.0, 1.0);
    back - (part * back as f32).round() as usize
}

pub fn grid_origin(place: Rect) -> (f32, f32) {
    (place.x + 10.0, place.y + 8.0)
}

fn grid_size(place: Rect, f: &Fonts) -> (usize, usize) {
    let cols = ((place.w - 20.0) / f.cell_w).floor().clamp(2.0, 2000.0) as usize;
    let rows = ((place.h - 16.0) / f.cell_h).floor().clamp(1.0, 1000.0) as usize;
    (cols, rows)
}

impl Model {
    pub fn new(
        cfg: Terminal,
        snapshot: Option<String>,
        cwd: Option<String>,
    ) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        let found = profiles::found();
        Ok(Self {
            ui: r.text_style(FONT, 12.5, WEIGHT_NORMAL, Align::Leading)?,
            ui_bold: r.text_style(FONT, 12.5, WEIGHT_SEMIBOLD, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 13.0, WEIGHT_NORMAL, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 9.5, WEIGHT_NORMAL, Align::Center)?,
            styles: kit::Styles::new(&r)?,
            renderer: r,
            profiles: profiles::all(found.clone(), &cfg),
            found,
            cfg,
            zoom: 0.0,
            fonts: Vec::new(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            size: (0.0, 0.0),
            focused: true,
            hover: None,
            link: None,
            opaque: snapshot.is_some(),
            maximized: false,
            fullscreen: false,
            quake: false,
            snapshot,
            cwd,
            last_title: String::new(),
            scale: 1.0,
            dark: false,
            over: Over::None,
            hits: Vec::new(),
            known: None,
        })
    }

    // --- Where things are ---------------------------------------------------------------------

    /// Where the tabs end.
    pub fn top(&self) -> f32 {
        if self.fullscreen { 6.0 } else { TAB_H }
    }

    fn tab_w(&self) -> f32 {
        let n = self.tabs.len().max(1) as f32;
        let room = self.size.0 - 2.0 * PAD - 2.0 * BTN - 16.0 - 3.0 * CAP_W - DRAG_ROOM;
        (room / n).clamp(TAB_MIN_W, TAB_W)
    }

    pub fn tab_rect(&self, i: usize) -> Rect {
        let w = self.tab_w();
        Rect::new(PAD + i as f32 * (w + 6.0), 8.0, w, TAB_H - 14.0)
    }

    /// The place among the tabs that a point is at.
    pub fn tab_at(&self, x: f32) -> usize {
        let i = ((x - PAD) / (self.tab_w() + 6.0)).floor().max(0.0) as usize;
        i.min(self.tabs.len().saturating_sub(1))
    }

    pub fn close_rect(&self, i: usize) -> Rect {
        let t = self.tab_rect(i);
        Rect::new(t.right() - 28.0, t.y + (t.h - 22.0) / 2.0, 22.0, 22.0)
    }

    pub fn new_rect(&self) -> Rect {
        let after = match self.tabs.len() {
            0 => PAD,
            n => self.tab_rect(n - 1).right() + 8.0,
        };
        Rect::new(after, 8.0 + (TAB_H - 14.0 - BTN) / 2.0, BTN, BTN)
    }

    pub fn profiles_rect(&self) -> Rect {
        let n = self.new_rect();
        Rect::new(n.right() + 2.0, n.y, 22.0, BTN)
    }

    /// The panel the panes are in.
    pub fn panel(&self) -> Rect {
        let top = self.top();
        Rect::new(
            PAD - 6.0,
            top,
            (self.size.0 - 2.0 * PAD + 12.0).max(0.0),
            (self.size.1 - top - PAD + 6.0).max(0.0),
        )
    }

    /// The panes that are seen, and where.
    pub fn places(&self) -> Vec<(usize, Rect)> {
        let t = self.tabs.get(self.active);
        t.map_or_else(Vec::new, |t| t.places(self.panel()))
    }

    pub fn place_of(&self, id: usize) -> Option<Rect> {
        self.places().into_iter().find(|p| p.0 == id).map(|p| p.1)
    }

    /// Minimize, maximize and close, at the top right.
    pub fn caption_rects(&self) -> [(Rect, Hit); 3] {
        let r = |i: f32| Rect::new(self.size.0 - (3.0 - i) * CAP_W, 0.0, CAP_W, CAP_H);
        [
            (r(0.0), Hit::Minimize),
            (r(1.0), Hit::Maximize),
            (r(2.0), Hit::CloseWindow),
        ]
    }

    pub fn divider_at(&self, x: f32, y: f32) -> Option<Divider> {
        let t = self.tabs.get(self.active).filter(|t| !t.zoomed)?;
        let all = t.root.dividers(self.panel());
        all.into_iter().find(|d| d.rect.contains(x, y))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let over = self.hits.iter().rev().find(|(r, _)| r.contains(x, y));
        if let Some((_, h)) = over {
            return Some(Hit::Over(*h));
        }
        if y < self.top() {
            if self.fullscreen {
                return None;
            }
            let mut caption = self.caption_rects().into_iter();
            if let Some((_, h)) = caption.find(|(r, _)| r.contains(x, y)) {
                return Some(h);
            }
            for i in 0..self.tabs.len() {
                if self.close_rect(i).contains(x, y) {
                    return Some(Hit::Close(i));
                }
                if self.tab_rect(i).contains(x, y) {
                    return Some(Hit::Tab(i));
                }
            }
            if self.new_rect().contains(x, y) {
                return Some(Hit::New);
            }
            if self.profiles_rect().contains(x, y) {
                return Some(Hit::Profiles);
            }
            return None;
        }
        if let Some(d) = self.divider_at(x, y) {
            return Some(Hit::Divider(d.beside));
        }
        for (id, place) in self.places() {
            if !self.pane_of(id).is_some_and(|p| p.offset > 0) {
                continue;
            }
            if back_chip(place).contains(x, y) {
                return Some(Hit::Back(id));
            }
            let t = scroll_track(place);
            if Rect::new(t.x - 6.0, t.y, t.w + 12.0, t.h).contains(x, y) {
                return Some(Hit::Bar(id));
            }
        }
        let mut places = self.places().into_iter();
        places.find(|p| p.1.contains(x, y)).map(|p| Hit::Grid(p.0))
    }

    /// The cell of a pane under a point (or the nearest one): its place in the view.
    pub fn view_cell(&self, id: usize, x: f32, y: f32) -> Option<(usize, usize)> {
        let place = self.place_of(id)?;
        let p = self.pane_of(id)?;
        let (cols, rows) = p.term.size();
        let (ox, oy) = grid_origin(place);
        let at = |v: f32, n: usize| v.floor().clamp(0.0, (n - 1) as f32) as usize;
        let col = at((x - ox) / p.fonts.cell_w, cols);
        let row = at((y - oy) / p.fonts.cell_h, rows);
        Some((col, row))
    }

    /// The same, by line number and column.
    pub fn cell_at(&self, id: usize, x: f32, y: f32) -> Option<At> {
        let (col, row) = self.view_cell(id, x, y)?;
        let p = self.pane_of(id)?;
        Some((p.term.screen_line().saturating_sub(p.offset) + row, col))
    }

    // --- Panes --------------------------------------------------------------------------------

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    /// The pane that is typed into.
    pub fn pane(&self) -> Option<&Pane> {
        self.tab().map(Tab::pane)
    }

    pub fn pane_mut(&mut self) -> Option<&mut Pane> {
        self.tab_mut().map(Tab::pane_mut)
    }

    pub fn pane_of(&self, id: usize) -> Option<&Pane> {
        self.tabs.iter().flat_map(|t| &t.panes).find(|p| p.id == id)
    }

    pub fn pane_of_mut(&mut self, id: usize) -> Option<&mut Pane> {
        self.tabs
            .iter_mut()
            .flat_map(|t| &mut t.panes)
            .find(|p| p.id == id)
    }

    pub fn panes_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        self.tabs.iter_mut().flat_map(|t| &mut t.panes)
    }

    /// The fonts and colors of a profile.
    fn look(&mut self, profile: Option<usize>) -> Option<(Rc<Fonts>, Look, Colors)> {
        let p = profile.and_then(|i| self.profiles.get(i));
        let word = |own: Option<&String>, usual: &String| {
            own.filter(|s| !s.is_empty()).unwrap_or(usual).clone()
        };
        let family = word(p.map(|p| &p.font), &self.cfg.font);
        let scheme = word(p.map(|p| &p.scheme), &self.cfg.scheme);
        let size = p.and_then(|p| p.size).unwrap_or(self.cfg.size);
        let size = (f32::from(size) + self.zoom).clamp(8.0, 32.0);
        let same = |f: &&Rc<Fonts>| f.family == family && f.size == size;
        let fonts = match self.fonts.iter().find(same) {
            Some(f) => f.clone(),
            None => {
                let mut f = Fonts::new(&self.renderer, &family, size).ok()?;
                // As it was asked for, also when there is no such font.
                f.family = family;
                let f = Rc::new(f);
                self.fonts.retain(|f| Rc::strong_count(f) > 1);
                self.fonts.push(f.clone());
                f
            }
        };
        let s = self.cfg.scheme(&scheme);
        let own = s.name == Scheme::OWN && s == Scheme::built_in()[0];
        let solid = f32::from(self.cfg.solid) / 100.0;
        let look = Look {
            own,
            bg: if own { (8, 8, 12) } else { s.bg },
            // Dark text needs what is behind it to be light.
            alpha: if s.light() { solid.max(0.92) } else { solid },
            cursor: s.cursor,
        };
        let colors = Colors {
            ansi: s.ansi,
            fg: s.fg,
            bg: s.bg,
            cursor: s.cursor,
        };
        Some((fonts, look, colors))
    }

    /// The settings changed, or the text's size.
    pub fn relook(&mut self) {
        self.profiles = profiles::all(self.found.clone(), &self.cfg);
        let limit = self.cfg.scrollback as usize;
        for t in 0..self.tabs.len() {
            for p in 0..self.tabs[t].panes.len() {
                let profile = self.tabs[t].panes[p].profile;
                let Some((fonts, look, colors)) = self.look(profile) else {
                    continue;
                };
                let pane = &mut self.tabs[t].panes[p];
                (pane.fonts, pane.look, pane.term.colors) = (fonts, look, colors);
                pane.term.set_limit(limit);
            }
        }
        self.fit();
    }

    /// Fits every pane into its place; whether that changed one's size.
    pub fn fit(&mut self) -> bool {
        if self.size.0 < 60.0 || self.size.1 < 60.0 {
            return false; // minimized
        }
        let area = self.panel();
        let mut changed = false;
        for t in &mut self.tabs {
            for (id, place) in t.places(area) {
                if let Some(p) = t.panes.iter_mut().find(|p| p.id == id) {
                    changed |= p.fit(place);
                }
            }
        }
        changed
    }

    /// CrowShell's own tools (crowfetch) run by name in every tab.
    fn path() -> String {
        let path = std::env::var("PATH").unwrap_or_default();
        let exe = std::env::current_exe().ok();
        match exe.as_ref().and_then(|p| p.parent()) {
            Some(dir) => format!("{};{path}", dir.display()),
            None => path,
        }
    }

    /// A pane that is to be in `place`, with its program.
    fn start(&mut self, win: Win, what: What, folder: Option<String>, place: Rect) -> Option<Pane> {
        let id = self.next_id;
        self.next_id += 1;
        let (profile, name) = match &what {
            What::Profile(i) => {
                let i = (*i).min(self.profiles.len() - 1);
                (Some(i), self.profiles[i].name.clone())
            }
            What::Line(_, name) => (None, name.clone()),
            What::Handed(h) => {
                let program = &h.start.program;
                let file = program.rsplit('\\').next().unwrap_or(program);
                let file = file.strip_suffix(".exe").unwrap_or(file);
                (
                    profiles::of_program(&self.profiles, program),
                    file.to_string(),
                )
            }
        };
        let (fonts, look, colors) = self.look(profile)?;
        let (cols, rows) = grid_size(place, &fonts);
        let mut term = Term::new(cols, rows);
        term.colors = colors;
        term.set_limit(self.cfg.scrollback as usize);
        let notify = pty::tell(win, MSG_PTY, id);
        let home = std::env::var("USERPROFILE").ok();
        let of_profile = profile.and_then(|i| self.profiles[i].folder.clone());
        let mut folder = folder.or(of_profile).or_else(|| self.cwd.clone()).or(home);
        // Nothing starts in a folder that is gone, nor in one that doesn't answer (the console
        // host clears what would be said of it, as the shell starts).
        let there = |f: &str| match self.known.as_ref().and_then(|k| k.get(f)) {
            Some(answer) => *answer,
            None => is_folder(f, PATIENCE),
        };
        if folder.as_deref().is_some_and(|f| there(f) != Some(true)) {
            folder = std::env::var("USERPROFILE").ok();
        }
        let (mut command, mut passing) = (None, false);
        let pty = match what {
            What::Handed(h) => {
                term.joining = true;
                if !h.start.title.is_empty() {
                    term.title = Some(h.start.title.clone());
                }
                passing = true;
                let p = Pty::adopt(h, notify);
                p.resize(cols as u16, rows as u16);
                p.belongs_to(win);
                Some(p)
            }
            What::Profile(_) | What::Line(..) => {
                let line = match what {
                    What::Line(line, _) => line,
                    _ => self.profiles[profile.unwrap_or(0)].command.clone(),
                };
                if profile.is_none() {
                    command = Some(line.clone());
                }
                let (marked, more) = match self.cfg.marks && profile.is_some() {
                    true => profiles::with_marks(&line),
                    false => (line.clone(), Vec::new()),
                };
                let path = Self::path();
                let mut env = vec![
                    ("CROWSHELL_TERMINAL", "1"),
                    ("TERM_PROGRAM", "CrowShell Terminal"),
                    ("COLORTERM", "truecolor"),
                    ("PATH", &path),
                ];
                env.extend(more.iter().map(|(k, v)| (*k, v.as_str())));
                let spawned = Pty::spawn(
                    &Command {
                        command_line: &marked,
                        cwd: folder.as_deref(),
                        env: &env,
                        cols: cols as u16,
                        rows: rows as u16,
                    },
                    notify,
                );
                match spawned {
                    Ok(p) => Some(p),
                    Err(e) => {
                        term.notice(&format!("Could not start {line}: {}", e.message()));
                        None
                    }
                }
            }
        };
        Some(Pane {
            id,
            profile,
            name,
            command,
            folder,
            exited: pty.is_none(),
            term,
            pty,
            offset: 0,
            passing,
            selection: None,
            marking: false,
            look,
            fonts,
            flash: None,
            sync: None,
        })
    }

    /// Opens a tab after the others, or after the active one.
    pub fn open_tab(&mut self, win: Win, what: What, folder: Option<String>) {
        let Some(pane) = self.start(win, what, folder, self.panel()) else {
            return;
        };
        let color = pane.profile.and_then(|i| self.profiles[i].color);
        self.tabs.push(Tab {
            root: Node::Leaf(pane.id),
            active: pane.id,
            zoomed: false,
            name: None,
            color,
            activity: false,
            panes: vec![pane],
        });
        self.active = self.tabs.len() - 1;
    }

    /// Splits the active pane; the new one is typed into.
    pub fn split(&mut self, win: Win, beside: bool, what: What, folder: Option<String>) {
        let area = self.panel();
        let Some(t) = self.tab_mut() else { return };
        t.zoomed = false;
        let from = t.active;
        let Some(place) = t.places(area).into_iter().find(|p| p.0 == from) else {
            return;
        };
        let least = panes::LEAST;
        let room = match beside {
            true => place.1.w >= 2.0 * least.0,
            false => place.1.h >= 2.0 * least.1,
        };
        if !room {
            return;
        }
        let half = match beside {
            true => Rect::new(0.0, 0.0, (place.1.w - panes::GAP) / 2.0, place.1.h),
            false => Rect::new(0.0, 0.0, place.1.w, (place.1.h - panes::GAP) / 2.0),
        };
        let Some(pane) = self.start(win, what, folder, half) else {
            return;
        };
        if let Some(t) = self.tab_mut() {
            t.root.split(from, beside, pane.id);
            t.active = pane.id;
            t.panes.push(pane);
        }
        self.fit();
    }

    /// Closes a pane, and its tab with the last one; whether there is none left at all.
    pub fn close_pane(&mut self, id: usize) -> bool {
        let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.id == id))
        else {
            return false;
        };
        let t = &mut self.tabs[i];
        let root = std::mem::replace(&mut t.root, Node::Leaf(id)).without(id);
        match root {
            None => self.close_tab(i),
            Some(root) => {
                t.root = root;
                t.panes.retain(|p| p.id != id); // closes its pseudoconsole
                if t.active == id {
                    t.active = t.root.panes()[0];
                    t.zoomed = false;
                }
                self.fit();
                false
            }
        }
    }

    /// Takes the active pane out of its tab into a tab of its own after it, with its program;
    /// false when it is the only one.
    pub fn pane_to_tab(&mut self) -> bool {
        let i = self.active;
        let Some(t) = self.tabs.get_mut(i).filter(|t| t.panes.len() > 1) else {
            return false;
        };
        let id = t.active;
        let (Some(k), Some(root)) = (
            t.panes.iter().position(|p| p.id == id),
            t.root.clone().without(id),
        ) else {
            return false;
        };
        t.root = root;
        t.active = t.root.panes()[0];
        t.zoomed = false;
        let pane = t.panes.remove(k);
        let color = pane.profile.and_then(|p| self.profiles.get(p)?.color);
        self.tabs.insert(
            i + 1,
            Tab {
                root: Node::Leaf(id),
                active: id,
                zoomed: false,
                name: None,
                color,
                activity: false,
                panes: vec![pane],
            },
        );
        self.active = i + 1;
        self.fit();
        true
    }

    /// Starts the program of a pane whose program ended again, in the same place and folder
    /// (in a new screen); false when there is nothing to start again.
    pub fn restart(&mut self, win: Win, id: usize) -> bool {
        let area = self.panel();
        let Some(t) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.id == id))
        else {
            return false;
        };
        let Some(place) = self.tabs[t].places(area).into_iter().find(|p| p.0 == id) else {
            return false;
        };
        let Some(p) = self.tabs[t].panes.iter().find(|p| p.id == id) else {
            return false;
        };
        // One that was handed over can't be asked for again.
        if !p.exited || p.passing {
            return false;
        }
        let what = match (&p.command, p.profile) {
            (Some(c), _) => What::Line(c.clone(), p.name.clone()),
            (None, Some(i)) => What::Profile(i),
            (None, None) => return false,
        };
        let folder = p.now_in();
        let Some(new) = self.start(win, what, folder, place.1) else {
            return false;
        };
        let tab = &mut self.tabs[t];
        tab.root.replace(id, new.id);
        if tab.active == id {
            tab.active = new.id;
        }
        if let Some(slot) = tab.panes.iter_mut().find(|p| p.id == id) {
            *slot = new; // the ended one's pseudoconsole closes
        }
        self.fit();
        true
    }

    /// Closes a tab; whether there is none left.
    pub fn close_tab(&mut self, i: usize) -> bool {
        if i < self.tabs.len() {
            self.tabs.remove(i); // closes its pseudoconsoles
        }
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        if let Some(t) = self.tab_mut() {
            t.activity = false;
        }
        self.tabs.is_empty()
    }

    pub fn switch(&mut self, i: usize) {
        if let Some(t) = self.tabs.get_mut(i) {
            t.activity = false;
            self.active = i;
        }
    }

    /// Moves a tab to another place.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from < self.tabs.len() && to < self.tabs.len() && from != to {
            let active = self.active;
            let t = self.tabs.remove(from);
            self.tabs.insert(to, t);
            self.active = if active == from {
                to
            } else {
                // Those between move up or down.
                let a = active - usize::from(active > from);
                a + usize::from(a >= to)
            };
        }
    }

    /// Reads what the program of a pane wrote, and says what that changed.
    pub fn on_output(&mut self, id: usize) -> Change {
        let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.id == id))
        else {
            return Change::Nothing;
        };
        let active = i == self.active;
        let place = self.place_of(id);
        let flash = self.cfg.bell != crow_config::terminal::Bell::Nothing;
        let close = self.cfg.close_on_exit;
        let tab = &mut self.tabs[i];
        let Some(p) = tab.panes.iter_mut().find(|p| p.id == id) else {
            return Change::Nothing;
        };
        let (cursor, shown) = (p.term.cursor, p.term.modes.cursor_visible);
        let before = p.flash;
        let mut change = Change::Nothing;
        if p.read() {
            let sync = p.term.modes.sync;
            let waited = p
                .sync
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(SYNC_MS));
            if sync && !waited {
                p.sync.get_or_insert_with(Instant::now);
                change = Change::Later;
            } else {
                // A frame that was waited for: the cursor may have been anywhere.
                let whole = p.sync.take().is_some();
                let mut rows = p.term.take_changed();
                if cursor != p.term.cursor || shown != p.term.modes.cursor_visible {
                    for r in [cursor.0, p.term.cursor.0] {
                        let (a, b) = rows.unwrap_or((r, r));
                        rows = Some((a.min(r), b.max(r)));
                    }
                }
                let rang = flash && p.flash != before;
                change = match (rows, place) {
                    (Some((a, b)), Some(place)) => {
                        let (top, h) = (grid_origin(place).1, p.fonts.cell_h);
                        if whole || rang || p.offset > 0 || p.selection.is_some() {
                            Change::Part(place)
                        } else {
                            Change::Part(Rect::new(
                                place.x,
                                top + a as f32 * h,
                                place.w,
                                (b + 1 - a) as f32 * h,
                            ))
                        }
                    }
                    (None, Some(place)) if rang => Change::Part(place),
                    (Some(_), None) | (None, None) if !active => {
                        // The tab strip's activity dot.
                        match std::mem::replace(&mut tab.activity, true) {
                            true => Change::Nothing,
                            false => Change::All,
                        }
                    }
                    _ => Change::Nothing,
                };
            }
        }
        let Some(p) = tab.panes.iter_mut().find(|p| p.id == id) else {
            return change;
        };
        let code = match &p.pty {
            Some(pty) if pty.exited() && !p.exited => pty.exit_code(),
            _ => return change,
        };
        // Its last words may have come after it was read.
        p.read();
        p.exited = true;
        p.sync = None;
        if p.passing || (close && code == 0) {
            return Change::Gone;
        }
        let name = p.name.clone();
        let again = p.profile.is_some() || p.command.is_some();
        let key = match (tab.panes.len(), again) {
            (1, true) => "Press Enter to close this tab, Ctrl+Shift+R to start it again.",
            (_, true) => "Press Enter to close this pane, Ctrl+Shift+R to start it again.",
            (1, false) => "Press Enter to close this tab.",
            (_, false) => "Press Enter to close this pane.",
        };
        let notice = format!("{name} ended (exit code {code}). {key}");
        if let Some(p) = tab.panes.iter_mut().find(|p| p.id == id) {
            p.term.notice(&notice);
        }
        Change::All
    }

    // --- What was open ------------------------------------------------------------------------

    /// What to write down, to open it again.
    pub fn session(&self) -> session::Session {
        let tabs = self.tabs.iter().map(|t| session::Tab {
            name: t.name.clone(),
            color: t.color,
            root: self.written(t, &t.root),
        });
        session::Session {
            active: self.active,
            tabs: tabs.collect(),
        }
    }

    fn written(&self, t: &Tab, n: &Node) -> session::Node {
        match n {
            Node::Leaf(id) => {
                let p = t.panes.iter().find(|p| p.id == *id);
                let profile = p
                    .and_then(|p| p.profile)
                    .and_then(|i| self.profiles.get(i))
                    .map(|p| p.name.clone());
                session::Node::Pane {
                    profile: profile.unwrap_or_default(),
                    command: p.and_then(|p| p.command.clone()).unwrap_or_default(),
                    folder: p.and_then(Pane::now_in).unwrap_or_default(),
                }
            }
            Node::Split {
                beside,
                share,
                parts,
            } => session::Node::Split {
                beside: *beside,
                share: *share,
                parts: Box::new([self.written(t, &parts[0]), self.written(t, &parts[1])]),
            },
        }
    }

    /// Opens what was written down. Whether the tabs' folders are there is asked of all at
    /// once first.
    pub fn reopen(&mut self, win: Win, s: &session::Session) {
        let mut folders: Vec<String> = Vec::new();
        for t in &s.tabs {
            t.root.folders(&mut folders);
        }
        let of_profiles = self.profiles.iter().filter_map(|p| p.folder.clone());
        folders.extend(of_profiles.chain(self.cwd.clone()));
        folders.extend(std::env::var("USERPROFILE").ok());
        folders.retain(|f| !f.is_empty());
        self.known = Some(are_folders(&folders, PATIENCE));
        self.reopen_tabs(win, s);
        self.known = None;
    }

    fn reopen_tabs(&mut self, win: Win, s: &session::Session) {
        for t in &s.tabs {
            let mut panes = Vec::new();
            let Some(root) = self.open_node(win, &t.root, self.panel(), &mut panes) else {
                continue;
            };
            self.tabs.push(Tab {
                active: root.panes()[0],
                root,
                zoomed: false,
                name: t.name.clone(),
                color: t.color,
                activity: false,
                panes,
            });
        }
        self.active = s.active.min(self.tabs.len().saturating_sub(1));
    }

    fn open_node(
        &mut self,
        win: Win,
        n: &session::Node,
        area: Rect,
        panes: &mut Vec<Pane>,
    ) -> Option<Node> {
        match n {
            session::Node::Pane {
                profile,
                command,
                folder,
            } => {
                let what = match command.as_str() {
                    "" => {
                        let i = profiles::named(&self.profiles, profile);
                        What::Profile(i.unwrap_or_else(|| self.usual()))
                    }
                    line => What::Line(line.into(), profiles::program_of(line).into()),
                };
                let folder = (!folder.is_empty()).then(|| folder.clone());
                let p = self.start(win, what, folder, area)?;
                let id = p.id;
                panes.push(p);
                Some(Node::Leaf(id))
            }
            session::Node::Split {
                beside,
                share,
                parts,
            } => {
                let halves = panes::cut(area, *beside, *share);
                let a = self.open_node(win, &parts[0], halves[0], panes);
                let b = self.open_node(win, &parts[1], halves[1], panes);
                match (a, b) {
                    (Some(a), Some(b)) => Some(Node::Split {
                        beside: *beside,
                        share: *share,
                        parts: Box::new([a, b]),
                    }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    /// The profile of a new tab.
    pub fn usual(&self) -> usize {
        profiles::named(&self.profiles, &self.cfg.start)
            .or_else(|| self.profiles.iter().position(|p| !p.hidden))
            .unwrap_or(0)
    }

    pub fn window_title(&self) -> String {
        match self.tab() {
            Some(t) => format!("{} — Terminal", t.title()),
            None => "Terminal".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_scrolls_as_far_as_it_is_dragged() {
        let track = Rect::new(0.0, 10.0, 3.0, 500.0);
        let (back, view) = (1000, 50);
        // At the top: all the way back; at the bottom: now.
        assert_eq!(offset_at(track, back, view, 0.0), back);
        assert_eq!(offset_at(track, back, view, 900.0), 0);
        // What is shown is where it was put.
        for offset in [1, 250, 500, 999] {
            let (top, h) = thumb(track, back, view, offset);
            let again = offset_at(track, back, view, top + h / 2.0);
            assert!(again.abs_diff(offset) <= 2, "{offset}: {again}");
        }
        // A bar too short to move in.
        let short = Rect::new(0.0, 0.0, 3.0, 20.0);
        assert_eq!(offset_at(short, 10, 5, 5.0), 0);
        assert_eq!(thumb(short, 10, 5, 3).1, 20.0);
    }

    #[test]
    fn what_is_selected_in_a_line() {
        let s = |from, to, block| Select { from, to, block };
        let line = s((3, 5), (1, 2), false);
        assert_eq!(line.of_line(0, 80), None);
        assert_eq!(line.of_line(1, 80), Some((2, 80)));
        assert_eq!(line.of_line(2, 80), Some((0, 80)));
        assert_eq!(line.of_line(3, 80), Some((0, 6)));
        let block = s((1, 9), (3, 2), true);
        assert_eq!(block.of_line(2, 80), Some((2, 10)));
    }

    /// A tab's folder on a share that is gone keeps the window waiting a moment, not 20 s.
    #[test]
    fn a_folder_that_does_not_answer_is_not_waited_for() {
        let here = std::env::temp_dir();
        assert_eq!(is_folder(&here.to_string_lossy(), PATIENCE), Some(true));
        let none = here.join("crow-terminal-none");
        assert_eq!(is_folder(&none.to_string_lossy(), PATIENCE), Some(false));
        // 192.0.2.1 is for documentation only (RFC 5737): no one is there.
        let t = Instant::now();
        let answer = is_folder(r"\\192.0.2.1\x", Duration::from_millis(300));
        assert_ne!(answer, Some(true));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    /// Five tabs on shares that are gone keep the start waiting once, not five times.
    #[test]
    fn folders_are_asked_together() {
        let here = std::env::temp_dir().to_string_lossy().into_owned();
        // 192.0.2.x is for documentation only (RFC 5737): no one is there.
        let mut all: Vec<String> = (1..=5).map(|i| format!(r"\\192.0.2.{i}\x")).collect();
        all.push(here.clone());
        all.push(all[0].clone());
        let t = Instant::now();
        let known = are_folders(&all, Duration::from_millis(400));
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(known.len(), 6);
        assert_eq!(known[&here], Some(true));
        assert!(all[..5].iter().all(|f| known[f] != Some(true)));
    }
}
