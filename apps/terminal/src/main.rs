//! CrowShell Terminal: PowerShell and Command Prompt in tabs, in a native window (Mica, dark
//! mode, Direct2D). Each tab runs its shell in a pseudoconsole (`crow_win32::pty`); the VT
//! model in [`vt`] keeps the screen and scrollback, and the window draws it.
//!
//! Profiles: PowerShell 7 (when installed), Windows PowerShell, Command Prompt, Git Bash
//! (when Git for Windows is installed) and each WSL distribution; the "v" menu lists them.
//!
//! Keys: Ctrl+Shift+T new tab (default profile), Ctrl+Shift+1..9 a tab of that profile,
//! Ctrl+Shift+W close tab, Ctrl+Tab / Ctrl+Shift+Tab switch tabs, Ctrl+C copy (with a
//! selection; otherwise it goes to the shell), Ctrl+V or Ctrl+Shift+V paste, Ctrl+Shift+C copy,
//! Shift+PgUp/PgDn scroll, Ctrl+= / Ctrl+- / Ctrl+0 or Ctrl+wheel text size. Mouse: drag to
//! select, double-click selects a word, right-click copies the selection or pastes.
//!
//! `crowshell-terminal [pwsh|powershell|cmd] [--cwd DIR]`, and
//! `crowshell-terminal --snapshot out.png [command line]` renders the window offscreen after
//! the command has run for a moment (`CROWSHELL_SNAPSHOT_MS`, default 2500).
//!
//! The window is drawn in software: a terminal is open all day, and the GPU's driver alone would
//! take more memory than everything else in it. What a program writes is drawn line by line,
//! so typing costs next to nothing.
//!
//! Known gaps: no mouse reporting to programs, no IME composition window of our own, lines are
//! not re-wrapped on resize (ConPTY repaints the screen), no ligatures.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod vt;
mod widths;

use std::process::ExitCode;
use std::time::Instant;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, MonoFont, Rect, Renderer, Surface, TextStyle,
    WEIGHT_BOLD, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::{window as wt, *};
use crow_ui::menu;
use crow_win32::dwm;
use crow_win32::msg::{self, *};
use crow_win32::pty::{Command, Pty};
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowOptions};
use crow_win32::{console, dpi};

use vt::{BOLD, Cell, Color as VtColor, DIM, HIDDEN, INVERSE, STRIKE, Term, UNDERLINE};

const CLASS: &str = "CrowShell.Terminal";
const MENU_CLASS: &str = "CrowShell.Terminal.Menu";
const MSG_PTY: u32 = WM_APP + 1;
const TIMER_SNAPSHOT: usize = 1;
const TIMER_RESIZE: usize = 2;
const TIMER_FIT: usize = 3;
const FIT_MS: u32 = 40;
/// Output waiting for the next frame.
const TIMER_OUTPUT: usize = 4;
/// Output is shown at once, but a program that keeps writing is not read more often than this.
const FRAME_MS: u32 = 10;

const TAB_H: f32 = 46.0;
const PAD: f32 = 14.0;
const TAB_W: f32 = 210.0;
const TAB_MIN_W: f32 = 120.0;
const BTN: f32 = 32.0;
/// Caption buttons: width and height.
const CAP_W: f32 = 46.0;
const CAP_H: f32 = 36.0;
/// Free title bar left of the caption buttons, to drag the window by.
const DRAG_ROOM: f32 = 72.0;
const DEFAULT_FONT: f32 = 13.0;
const SNAPSHOT_SIZE: (f32, f32) = (1100.0, 680.0);

/// The 16 ANSI colors, CrowShell's own scheme (Lucent hues on dark glass).
const PALETTE: [(u8, u8, u8); 16] = [
    (44, 44, 50),
    (255, 95, 87),
    (48, 209, 88),
    (255, 214, 10),
    (10, 132, 255),
    (191, 90, 242),
    (100, 210, 255),
    (214, 214, 222),
    (118, 118, 128),
    (255, 133, 125),
    (110, 230, 140),
    (255, 230, 110),
    (94, 172, 255),
    (218, 143, 255),
    (152, 230, 255),
    (250, 250, 252),
];
const DEFAULT_FG: Rgb = (236, 236, 242);

type Rgb = (u8, u8, u8);
/// A filled part of a cell: x, y, width, height as fractions of the cell.
type Part = (f32, f32, f32, f32);

struct Profile {
    name: String,
    command: String,
}

/// PowerShell 7 (where installed), Windows PowerShell, Command Prompt, Git Bash (where Git
/// for Windows is installed) and each WSL distribution.
fn profiles() -> Vec<Profile> {
    let mut v = Vec::new();
    let pwsh = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("pwsh.exe"))
                .find(|f| f.is_file())
        })
        .unwrap_or_default()
        .or_else(|| {
            let f = std::path::PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
            f.is_file().then_some(f)
        });
    if let Some(p) = pwsh {
        v.push(Profile {
            name: "PowerShell".into(),
            command: format!("\"{}\" -NoLogo", p.display()),
        });
    }
    v.push(Profile {
        name: "Windows PowerShell".into(),
        command: "powershell.exe -NoLogo".into(),
    });
    v.push(Profile {
        name: "Command Prompt".into(),
        command: "cmd.exe".into(),
    });
    // Git for Windows: its bash, as a login shell (so its profile and prompt load).
    let git_bash = ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|base| {
            let base = std::path::PathBuf::from(base);
            [
                base.join("Git").join("bin").join("bash.exe"),
                base.join("Programs")
                    .join("Git")
                    .join("bin")
                    .join("bash.exe"),
            ]
        })
        .find(|p| p.is_file());
    if let Some(bash) = git_bash {
        v.push(Profile {
            name: "Git Bash".into(),
            command: format!("\"{}\" --login -i", bash.display()),
        });
    }
    for d in crow_win32::installed::wsl_distributions() {
        v.push(Profile {
            command: format!("wsl.exe -d \"{d}\""),
            name: d,
        });
    }
    v
}

/// Command Prompt's console glyph; a code glyph for the PowerShells.
fn profile_glyph(profiles: &[Profile], i: usize) -> char {
    match profiles.get(i) {
        Some(p) if p.name == "Command Prompt" => '\u{E756}',
        Some(p) if p.name == "Git Bash" || p.command.starts_with("wsl.exe") => '\u{E7C3}',
        _ => '\u{E943}',
    }
}

struct Tab {
    id: usize,
    profile: usize,
    term: Term,
    pty: Option<Pty>,
    /// Lines scrolled back from the live screen.
    offset: usize,
    exited: bool,
    /// Output arrived while another tab was shown.
    activity: bool,
}

impl Tab {
    fn title(&self, profiles: &[Profile]) -> String {
        match &self.term.title {
            Some(t) if !t.trim().is_empty() => {
                let t = t.trim();
                let t = t.strip_prefix("Administrator: ").unwrap_or(t);
                // Shells put their executable's full path in the title ("C:\Windows\system32\
                // cmd.exe - ping"): show the program's name and what it runs.
                let lower = t.to_ascii_lowercase();
                if let Some(end) = lower.find(".exe") {
                    let start = t[..end].rfind(['\\', '/']).map_or(0, |i| i + 1);
                    let program = &t[start..end];
                    let name = match program.to_ascii_lowercase().as_str() {
                        "cmd" => "Command Prompt",
                        "pwsh" => "PowerShell",
                        "powershell" => "Windows PowerShell",
                        _ => program,
                    };
                    let rest = t[end + 4..].trim_start_matches([' ', '-']).trim();
                    return if rest.is_empty() {
                        name.to_string()
                    } else {
                        format!("{name}: {rest}")
                    };
                }
                t.to_string()
            }
            _ => profiles
                .get(self.profile)
                .map_or("Terminal", |p| p.name.as_str())
                .to_string(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Tab(usize),
    Close(usize),
    New,
    Profiles,
    Grid,
    /// The window's own caption buttons (the title bar is ours).
    Minimize,
    Maximize,
    CloseWindow,
}

/// What a program's output changed on the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Change {
    Nothing,
    /// Only these lines of the screen (first, last).
    Rows(usize, usize),
    All,
}

struct Model {
    renderer: Renderer,
    font_size: f32,
    /// The fonts of `mono` and `mono_bold`, for characters that need no laying out; `None`
    /// when the font could not be opened.
    runs: Option<MonoFont>,
    runs_bold: Option<MonoFont>,
    mono: TextStyle,
    mono_bold: TextStyle,
    /// For symbols wider than the one column they get.
    mono_small: TextStyle,
    /// Whether a symbol is such a one (measured once).
    oversize: std::cell::RefCell<std::collections::HashMap<char, bool>>,
    ui: TextStyle,
    ui_bold: TextStyle,
    glyph: TextStyle,
    glyph_small: TextStyle,
    cell_w: f32,
    cell_h: f32,
    profiles: Vec<Profile>,
    tabs: Vec<Tab>,
    active: usize,
    next_id: usize,
    cols: usize,
    rows: usize,
    /// (anchor, end) in absolute lines and columns.
    selection: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
    focused: bool,
    hover: Option<Hit>,
    opaque: bool,
    /// The window is maximized (the caption shows Restore).
    maximized: bool,
    snapshot: Option<String>,
    cwd: Option<String>,
    last_title: String,
    /// Device pixels per DIP of the target being drawn.
    scale: f32,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn rgb(c: (u8, u8, u8)) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

fn indexed(i: u8) -> (u8, u8, u8) {
    match i {
        0..=15 => PALETTE[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => {
            let g = 8 + (i - 232) * 10;
            (g, g, g)
        }
    }
}

fn resolve(c: VtColor) -> Option<(u8, u8, u8)> {
    match c {
        VtColor::Default => None,
        VtColor::Indexed(i) => Some(indexed(i)),
        VtColor::Rgb(r, g, b) => Some((r, g, b)),
    }
}

/// Foreground and (non-default) background of a cell, after bold-brightening and inverse.
fn cell_colors(c: &Cell) -> (Rgb, Option<Rgb>) {
    let mut fg = match c.attr.fg {
        VtColor::Indexed(i) if i < 8 && c.attr.flags & BOLD != 0 => PALETTE[i as usize + 8],
        other => resolve(other).unwrap_or(DEFAULT_FG),
    };
    let mut bg = resolve(c.attr.bg);
    if c.attr.flags & INVERSE != 0 {
        let b = bg.unwrap_or((20, 20, 24));
        bg = Some(fg);
        fg = b;
    }
    (fg, bg)
}

/// Quadrant and half blocks drawn as rectangles, so pictures made of them have no seams.
/// Returns the filled parts as fractions (x, y, w, h) of the cell, and the opacity.
fn block_parts(ch: char) -> Option<(&'static [Part], f32)> {
    const FULL: &[Part] = &[(0.0, 0.0, 1.0, 1.0)];
    Some(match ch {
        '█' => (FULL, 1.0),
        '▀' => (&[(0.0, 0.0, 1.0, 0.5)], 1.0),
        '▄' => (&[(0.0, 0.5, 1.0, 0.5)], 1.0),
        '▌' => (&[(0.0, 0.0, 0.5, 1.0)], 1.0),
        '▐' => (&[(0.5, 0.0, 0.5, 1.0)], 1.0),
        '░' => (FULL, 0.25),
        '▒' => (FULL, 0.5),
        '▓' => (FULL, 0.75),
        '▖' => (&[(0.0, 0.5, 0.5, 0.5)], 1.0),
        '▗' => (&[(0.5, 0.5, 0.5, 0.5)], 1.0),
        '▘' => (&[(0.0, 0.0, 0.5, 0.5)], 1.0),
        '▝' => (&[(0.5, 0.0, 0.5, 0.5)], 1.0),
        _ => return None,
    })
}

/// Characters drawn with the terminal's own font when it has them, one column each: letters,
/// punctuation, lines and Braille. (Others may need another font, or be emoji.)
fn needs_no_layout(c: char) -> bool {
    matches!(
        c as u32,
        0x20..=0x7E
            | 0xA1..=0x24F
            | 0x370..=0x52F
            | 0x2010..=0x2027
            | 0x2030..=0x203B
            | 0x2500..=0x257F
            | 0x2800..=0x28FF
    )
}

impl Model {
    fn new(snapshot: Option<String>, cwd: Option<String>) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        let mut m = Self {
            ui: r.text_style(FONT, 12.5, WEIGHT_NORMAL, Align::Leading)?,
            ui_bold: r.text_style(FONT, 12.5, WEIGHT_SEMIBOLD, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 13.0, WEIGHT_NORMAL, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 9.5, WEIGHT_NORMAL, Align::Center)?,
            mono: r
                .text_style("Cascadia Mono", DEFAULT_FONT, WEIGHT_NORMAL, Align::Leading)?
                .untrimmed()?,
            mono_small: r.text_style("Cascadia Mono", 8.0, WEIGHT_NORMAL, Align::Center)?,
            oversize: Default::default(),
            mono_bold: r
                .text_style("Cascadia Mono", DEFAULT_FONT, WEIGHT_BOLD, Align::Leading)?
                .untrimmed()?,
            renderer: r,
            runs: None,
            runs_bold: None,
            font_size: DEFAULT_FONT,
            cell_w: 8.0,
            cell_h: 17.0,
            profiles: profiles(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            cols: 100,
            rows: 30,
            selection: None,
            selecting: false,
            focused: true,
            hover: None,
            opaque: snapshot.is_some(),
            maximized: false,
            snapshot,
            cwd,
            last_title: String::new(),
            scale: 1.0,
        };
        m.set_font(DEFAULT_FONT)?;
        Ok(m)
    }

    fn set_font(&mut self, size: f32) -> crow_render::Result<()> {
        let size = size.clamp(8.0, 32.0);
        let family = if std::path::Path::new(r"C:\Windows\Fonts\CascadiaMono.ttf").exists() {
            "Cascadia Mono"
        } else {
            "Consolas"
        };
        let r = &self.renderer;
        self.mono = r
            .text_style(family, size, WEIGHT_NORMAL, Align::Leading)?
            .untrimmed()?;
        self.mono_bold = r
            .text_style(family, size, WEIGHT_BOLD, Align::Leading)?
            .untrimmed()?;
        self.mono_small = r
            .text_style(family, size * 0.58, WEIGHT_NORMAL, Align::Center)?
            .untrimmed()?;
        self.oversize.borrow_mut().clear();
        self.font_size = size;
        let sample = utf16(&"M".repeat(40));
        self.cell_w = (r.measure(&sample, &self.mono) / 40.0).max(1.0);
        self.cell_h = r.measure_height(&utf16("Mg"), &self.mono, 1000.0).max(size) + 2.0;
        let font = |weight, style| r.mono_font(family, size, weight, style, self.cell_w).ok();
        self.runs = font(WEIGHT_NORMAL, &self.mono);
        self.runs_bold = font(WEIGHT_BOLD, &self.mono_bold);
        Ok(())
    }

    fn tab_strip_widths(&self, size: (f32, f32)) -> f32 {
        let n = self.tabs.len().max(1) as f32;
        let room = size.0 - 2.0 * PAD - 2.0 * BTN - 16.0 - 3.0 * CAP_W - DRAG_ROOM;
        (room / n).clamp(TAB_MIN_W, TAB_W)
    }

    fn tab_rect(&self, i: usize, size: (f32, f32)) -> Rect {
        let w = self.tab_strip_widths(size);
        Rect::new(PAD + i as f32 * (w + 6.0), 8.0, w, TAB_H - 14.0)
    }

    fn close_rect(&self, i: usize, size: (f32, f32)) -> Rect {
        let t = self.tab_rect(i, size);
        Rect::new(t.right() - 28.0, t.y + (t.h - 22.0) / 2.0, 22.0, 22.0)
    }

    fn new_rect(&self, size: (f32, f32)) -> Rect {
        let after = if self.tabs.is_empty() {
            PAD
        } else {
            self.tab_rect(self.tabs.len() - 1, size).right() + 8.0
        };
        Rect::new(after, 8.0 + (TAB_H - 14.0 - BTN) / 2.0, BTN, BTN)
    }

    fn profiles_rect(&self, size: (f32, f32)) -> Rect {
        let n = self.new_rect(size);
        Rect::new(n.right() + 2.0, n.y, 22.0, BTN)
    }

    /// The panel the terminal text sits on.
    fn panel(&self, size: (f32, f32)) -> Rect {
        Rect::new(
            PAD - 6.0,
            TAB_H,
            size.0 - 2.0 * PAD + 12.0,
            size.1 - TAB_H - PAD + 6.0,
        )
    }

    fn grid_origin(&self, size: (f32, f32)) -> (f32, f32) {
        let p = self.panel(size);
        (p.x + 10.0, p.y + 8.0)
    }

    fn grid_size(&self, size: (f32, f32)) -> (usize, usize) {
        let p = self.panel(size);
        let cols = ((p.w - 20.0) / self.cell_w).floor().max(2.0) as usize;
        let rows = ((p.h - 16.0) / self.cell_h).floor().max(1.0) as usize;
        (cols, rows)
    }

    /// Minimize, maximize and close, at the top right.
    fn caption_rects(&self, size: (f32, f32)) -> [(Rect, Hit); 3] {
        let r = |i: f32| Rect::new(size.0 - (3.0 - i) * CAP_W, 0.0, CAP_W, CAP_H);
        [
            (r(0.0), Hit::Minimize),
            (r(1.0), Hit::Maximize),
            (r(2.0), Hit::CloseWindow),
        ]
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if let Some((_, h)) = self
            .caption_rects(size)
            .into_iter()
            .find(|(r, _)| r.contains(x, y))
        {
            return Some(h);
        }
        if y < TAB_H {
            for i in 0..self.tabs.len() {
                if self.close_rect(i, size).contains(x, y) {
                    return Some(Hit::Close(i));
                }
                if self.tab_rect(i, size).contains(x, y) {
                    return Some(Hit::Tab(i));
                }
            }
            if self.new_rect(size).contains(x, y) {
                return Some(Hit::New);
            }
            if self.profiles_rect(size).contains(x, y) {
                return Some(Hit::Profiles);
            }
            return None;
        }
        self.panel(size).contains(x, y).then_some(Hit::Grid)
    }

    /// The cell under a point, in absolute lines.
    fn cell_at(&self, size: (f32, f32), x: f32, y: f32) -> Option<(usize, usize)> {
        let tab = self.tabs.get(self.active)?;
        let (ox, oy) = self.grid_origin(size);
        let col = ((x - ox) / self.cell_w)
            .floor()
            .clamp(0.0, (self.cols - 1) as f32) as usize;
        let row = ((y - oy) / self.cell_h)
            .floor()
            .clamp(0.0, (self.rows - 1) as f32) as usize;
        let sb = tab.term.scrollback.len();
        Some((sb - tab.offset.min(sb) + row, col))
    }

    fn open_tab(&mut self, win: Win, profile: usize, command: Option<String>) {
        let profile = profile.min(self.profiles.len() - 1);
        let id = self.next_id;
        self.next_id += 1;
        let line = command.unwrap_or_else(|| self.profiles[profile].command.clone());
        let home = std::env::var("USERPROFILE").ok();
        let cwd = self.cwd.clone().or(home);
        let mut term = Term::new(self.cols, self.rows);
        // CrowShell's own tools (crowfetch) run by name in every tab.
        let path = match std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.parent()?.to_owned()))
        {
            Some(dir) => format!(
                "{};{}",
                dir.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
            None => std::env::var("PATH").unwrap_or_default(),
        };
        let pty = Pty::spawn(
            &Command {
                command_line: &line,
                cwd: cwd.as_deref(),
                env: &[
                    ("CROWSHELL_TERMINAL", "1"),
                    ("TERM_PROGRAM", "CrowShell Terminal"),
                    ("COLORTERM", "truecolor"),
                    ("PATH", &path),
                ],
                cols: self.cols as u16,
                rows: self.rows as u16,
            },
            win,
            MSG_PTY,
            id,
        );
        let pty = match pty {
            Ok(p) => Some(p),
            Err(e) => {
                term.notice(&format!("Could not start {line}: {e}"));
                None
            }
        };
        self.tabs.push(Tab {
            id,
            profile,
            exited: pty.is_none(),
            term,
            pty,
            offset: 0,
            activity: false,
        });
        self.active = self.tabs.len() - 1;
        self.selection = None;
    }

    fn close_tab(&mut self, win: Win, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.tabs.remove(i); // closes its pseudoconsole
        if self.tabs.is_empty() {
            win.close();
            return;
        }
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.selection = None;
    }

    fn switch(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.active = i;
            self.tabs[i].activity = false;
            self.selection = None;
        }
    }

    fn on_output(&mut self, id: usize) -> Change {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return Change::Nothing;
        };
        let active = idx == self.active;
        let selected = self.selection.is_some();
        let tab = &mut self.tabs[idx];
        let Some(pty) = tab.pty.as_ref() else {
            return Change::Nothing;
        };
        let mut change = Change::Nothing;
        let out = pty.take_output();
        if !out.is_empty() {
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
            let cursor = (tab.term.cursor, tab.term.cursor_visible);
            tab.term.feed(&out);
            let replies = tab.term.take_responses();
            if !replies.is_empty() {
                let _ = pty.write(&replies);
            }
            let scrolled = tab.term.take_scrolled();
            let back = tab.offset > 0;
            if back {
                tab.offset = (tab.offset + scrolled).min(tab.term.scrollback.len());
            }
            let mut rows = tab.term.take_changed();
            if cursor != (tab.term.cursor, tab.term.cursor_visible) {
                for r in [cursor.0.0, tab.term.cursor.0] {
                    let (a, b) = rows.unwrap_or((r, r));
                    rows = Some((a.min(r), b.max(r)));
                }
            }
            change = match rows {
                _ if !active => {
                    // The tab strip's activity dot.
                    if std::mem::replace(&mut tab.activity, true) {
                        Change::Nothing
                    } else {
                        Change::All
                    }
                }
                _ if back || selected => Change::All,
                Some((a, b)) => Change::Rows(a, b),
                None => Change::Nothing,
            };
        }
        if pty.exited() && !tab.exited {
            tab.exited = true;
            let code = pty.exit_code();
            let name = &self.profiles[tab.profile].name;
            tab.term.notice(&format!(
                "{name} ended (exit code {code}). Press Enter to close this tab."
            ));
            change = Change::All;
        }
        change
    }

    /// The part of the window lines `a` to `b` of the screen are in, in DIPs.
    fn rows_area(&self, size: (f32, f32), a: usize, b: usize) -> Rect {
        let p = self.panel(size);
        let y = self.grid_origin(size).1 + a as f32 * self.cell_h;
        Rect::new(p.x, y, p.w, (b + 1 - a) as f32 * self.cell_h)
    }

    fn resize_grid(&mut self, size: (f32, f32)) {
        let (cols, rows) = self.grid_size(size);
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        for t in &mut self.tabs {
            t.term.resize(cols, rows);
            t.offset = t.offset.min(t.term.scrollback.len());
            if let Some(p) = &t.pty {
                let _ = p.resize(cols as u16, rows as u16);
            }
        }
        self.selection = None;
    }

    /// Sends input to the program; returns whether that changes what is shown (the view was
    /// scrolled back, or something was selected).
    fn send(&mut self, bytes: &[u8]) -> bool {
        let mut shown = self.selection.take().is_some();
        if let Some(t) = self.tabs.get_mut(self.active) {
            shown |= std::mem::take(&mut t.offset) > 0;
            if let Some(p) = &t.pty
                && !t.exited
            {
                let _ = p.write(bytes);
            }
        }
        shown
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let t = self.tabs.get(self.active)?;
        let s = t.term.text(a, b);
        (!s.is_empty()).then_some(s)
    }

    fn paste(&mut self, win: Win) {
        let Some(text) = crow_win32::clipboard::get_text(win) else {
            return;
        };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self
            .tabs
            .get(self.active)
            .is_some_and(|t| t.term.bracketed_paste);
        let mut bytes = Vec::new();
        if bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
        }
        bytes.extend_from_slice(text.as_bytes());
        if bracketed {
            bytes.extend_from_slice(b"\x1b[201~");
        }
        self.send(&bytes);
    }

    fn copy(&mut self, win: Win) -> bool {
        match self.selected_text() {
            Some(s) => {
                let _ = crow_win32::clipboard::set_text(win, &s);
                self.selection = None;
                true
            }
            None => false,
        }
    }

    fn select_word(&mut self, at: (usize, usize)) {
        let Some(t) = self.tabs.get(self.active) else {
            return;
        };
        let line = t.term.abs_line(at.0);
        let is_word = |c: &Cell| !c.ch.is_whitespace() && !"\"'()[]{}<>|;,".contains(c.ch);
        if !line.get(at.1).is_some_and(is_word) {
            return;
        }
        let mut a = at.1;
        while a > 0 && line.get(a - 1).is_some_and(is_word) {
            a -= 1;
        }
        let mut b = at.1;
        while line.get(b + 1).is_some_and(is_word) {
            b += 1;
        }
        self.selection = Some(((at.0, a), (at.0, b)));
    }

    /// Draws what is in `area` (the rest is clipped away).
    fn draw(&self, c: &mut Canvas<'_>, size: (f32, f32), area: Rect) {
        c.clear(if self.opaque {
            wt::BASE_OPAQUE
        } else {
            wt::base()
        });
        crow_ui::glass::sheen(c);
        if area.y < TAB_H {
            self.draw_tabs(c, size);
        }
        let p = self.panel(size);
        c.fill_round_rect_on_base(p, 12.0, Color::rgba(8, 8, 12, 0.55));
        c.stroke_round_rect(p.inset(0.5, 0.5), 11.5, wt::BORDER, 1.0);
        if let Some(t) = self.tabs.get(self.active) {
            c.clip(p.inset(1.0, 1.0), |c| self.draw_grid(c, size, area, t));
            if t.offset > 0 {
                self.draw_scroll_hint(c, p, t);
            }
        }
    }

    fn draw_caption(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        for (r, h) in self.caption_rects(size) {
            let glyph = match h {
                Hit::Minimize => "\u{E921}",
                Hit::Maximize if self.maximized => "\u{E923}",
                Hit::Maximize => "\u{E922}",
                _ => "\u{E8BB}",
            };
            let hover = self.hover == Some(h);
            if hover {
                c.fill_rect(
                    r,
                    if h == Hit::CloseWindow {
                        Color::rgba(196, 43, 28, 1.0)
                    } else {
                        Color::rgba(255, 255, 255, 0.08)
                    },
                );
            }
            c.text(
                &utf16(glyph),
                &self.glyph_small,
                r,
                if hover || self.focused { TEXT } else { FAINT },
            );
        }
    }

    fn draw_tabs(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        self.draw_caption(c, size);
        for (i, t) in self.tabs.iter().enumerate() {
            let r = self.tab_rect(i, size);
            let active = i == self.active;
            let hover = matches!(self.hover, Some(Hit::Tab(h) | Hit::Close(h)) if h == i);
            if active {
                c.fill_round_rect(r, 10.0, Color::rgba(255, 255, 255, 0.10));
                c.stroke_round_rect(r.inset(0.5, 0.5), 9.5, wt::BORDER, 1.0);
                c.fill_round_rect(
                    Rect::new(r.x + 14.0, r.bottom() - 3.0, 18.0, 3.0),
                    1.5,
                    ACCENT,
                );
            } else if hover {
                c.fill_round_rect(r, 10.0, Color::rgba(255, 255, 255, 0.05));
            }
            let glyph = profile_glyph(&self.profiles, t.profile);
            let gc = if t.exited {
                FAINT
            } else if active {
                ACCENT
            } else {
                MUTED
            };
            c.text(
                &utf16(&glyph.to_string()),
                &self.glyph,
                Rect::new(r.x + 8.0, r.y, 28.0, r.h),
                gc,
            );
            let show_close = active || hover;
            let tw = r.w - 40.0 - if show_close { 28.0 } else { 8.0 };
            c.text(
                &utf16(&t.title(&self.profiles)),
                if active { &self.ui_bold } else { &self.ui },
                Rect::new(r.x + 36.0, r.y, tw, r.h),
                if active { TEXT } else { MUTED },
            );
            if t.activity && !active {
                c.fill_ellipse(r.right() - 16.0, r.y + r.h / 2.0, 3.0, 3.0, ACCENT);
            } else if show_close {
                let cr = self.close_rect(i, size);
                if self.hover == Some(Hit::Close(i)) {
                    c.fill_round_rect(cr, 6.0, Color::rgba(255, 255, 255, 0.12));
                }
                c.text(&utf16("\u{E711}"), &self.glyph_small, cr, MUTED);
            }
        }
        for (rect, glyph, hit) in [
            (self.new_rect(size), "\u{E710}", Hit::New),
            (self.profiles_rect(size), "\u{E70D}", Hit::Profiles),
        ] {
            if self.hover == Some(hit) {
                c.fill_round_rect(rect, 8.0, Color::rgba(255, 255, 255, 0.10));
            }
            let style = if hit == Hit::New {
                &self.glyph
            } else {
                &self.glyph_small
            };
            c.text(&utf16(glyph), style, rect, MUTED);
        }
    }

    fn draw_grid(&self, c: &mut Canvas<'_>, size: (f32, f32), area: Rect, t: &Tab) {
        let (ox, oy) = self.grid_origin(size);
        let (cw, ch) = (self.cell_w, self.cell_h);
        let sel = self
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        let sb = t.term.scrollback.len();
        let first_abs = sb - t.offset.min(sb);
        // Lines are drawn over each other's edges: the ones next to the area, too.
        let row = |y: f32| ((y - oy) / ch).floor() as isize;
        let first = (row(area.y) - 1).clamp(0, self.rows as isize) as usize;
        let last = (row(area.bottom()) + 2).clamp(0, self.rows as isize) as usize;
        for y in first..last {
            let line = t.term.view_line(y, t.offset);
            let line = &*line;
            let ry = oy + y as f32 * ch;
            // Backgrounds, merged per run of the same color.
            let mut x = 0;
            while x < line.len() {
                let (_, bg) = cell_colors(&line[x]);
                let start = x;
                while x < line.len() && cell_colors(&line[x]).1 == bg {
                    x += 1;
                }
                if let Some(bg) = bg {
                    c.fill_rect(
                        self.snapped(ox + start as f32 * cw, ry, (x - start) as f32 * cw, ch),
                        rgb(bg),
                    );
                }
            }
            // The selection.
            let abs = first_abs + y;
            if let Some((a, b)) = sel
                && abs >= a.0
                && abs <= b.0
            {
                let from = if abs == a.0 { a.1 } else { 0 };
                let to = if abs == b.0 { b.1 + 1 } else { self.cols };
                if to > from {
                    c.fill_rect(
                        Rect::new(ox + from as f32 * cw, ry, (to - from) as f32 * cw, ch),
                        ACCENT.with_alpha(0.38),
                    );
                }
            }
            self.draw_line_text(c, line, ox, ry);
        }
        // The cursor: a soft accent block, outlined while the window is not focused.
        if t.offset == 0 && t.term.cursor_visible && !t.exited {
            let (r, col) = t.term.cursor;
            let rect = Rect::new(ox + col as f32 * cw, oy + r as f32 * ch, cw, ch);
            if self.focused {
                c.fill_round_rect(rect, 2.0, ACCENT.with_alpha(0.75));
            } else {
                c.stroke_round_rect(rect.inset(0.5, 0.5), 2.0, ACCENT, 1.0);
            }
        }
    }

    fn draw_line_text(&self, c: &mut Canvas<'_>, line: &[Cell], ox: f32, ry: f32) {
        let (cw, ch) = (self.cell_w, self.cell_h);
        let mut x = 0;
        while x < line.len() {
            let cell = line[x];
            if cell.wide == 2 || cell.attr.flags & HIDDEN != 0 {
                x += 1;
                continue;
            }
            let (fg, _) = cell_colors(&cell);
            let alpha = if cell.attr.flags & DIM != 0 { 0.6 } else { 1.0 };
            let color = Color::rgba(fg.0, fg.1, fg.2, alpha);
            let cx = ox + x as f32 * cw;
            if let Some((parts, a)) = block_parts(cell.ch) {
                for &(px, py, pw, ph) in parts {
                    c.fill_rect(
                        self.snapped(cx + px * cw, ry + py * ch, pw * cw, ph * ch),
                        color.with_alpha(alpha * a),
                    );
                }
                x += 1;
                continue;
            }
            let (style, font) = if cell.attr.flags & BOLD != 0 {
                (&self.mono_bold, &self.runs_bold)
            } else {
                (&self.mono, &self.runs)
            };
            if let Some(font) = font {
                let plain = |x: usize| {
                    line.get(x).is_some_and(|n| {
                        n.attr == cell.attr
                            && n.wide == 0
                            && needs_no_layout(n.ch)
                            && font.has(n.ch)
                            && (n.ch.is_ascii()
                                || line.get(x + 1).is_none_or(|m| !widths::joins(m.ch)))
                    })
                };
                let start = x;
                while plain(x) {
                    x += 1;
                }
                let run = &line[start..x];
                if !run.is_empty() {
                    let w = run.len() as f32 * cw;
                    if run.iter().any(|n| n.ch != ' ') {
                        let chars = run.iter().map(|n| n.ch);
                        if run.iter().all(|n| n.ch.is_ascii()) {
                            c.mono_text(chars, font, cx, (ry, ch), color);
                        } else {
                            // Lines are taller than a row; they end at its edge.
                            c.clip(Rect::new(cx, ry, w + cw, ch), |c| {
                                c.mono_text(chars, font, cx, (ry, ch), color)
                            });
                        }
                    }
                    self.decorate(c, cell.attr.flags, cx, ry, w, color);
                    continue;
                }
            }
            if !cell.ch.is_ascii() || cell.wide == 1 {
                let w = if cell.wide == 1 { 2 } else { 1 };
                // Marks that follow are drawn onto it (they have cells of their own).
                let mut text = cell.ch.to_string();
                let mut next = x + w;
                while let Some(n) = line.get(next).filter(|n| widths::joins(n.ch)) {
                    text.push(n.ch);
                    next += n.wide.max(1) as usize;
                }
                let room = (next - x) as f32 * cw;
                let units = utf16(&text);
                let over = cell.wide == 0
                    && *self
                        .oversize
                        .borrow_mut()
                        .entry(cell.ch)
                        .or_insert_with(|| {
                            self.renderer.measure(&utf16(&cell.ch.to_string()), style) > cw * 1.25
                        });
                if over {
                    let at = Rect::new(cx - cw * 0.5, ry, room + cw, ch);
                    c.text(&units, &self.mono_small, at, color);
                } else {
                    c.text(&units, style, Rect::new(cx, ry, room + cw, ch), color);
                }
                self.decorate(c, cell.attr.flags, cx, ry, room, color);
                x = next;
                continue;
            }
            // A run of ASCII cells with the same look.
            let start = x;
            let mut run = String::new();
            while x < line.len() {
                let n = line[x];
                if n.attr != cell.attr || !n.ch.is_ascii() || n.wide != 0 {
                    break;
                }
                run.push(n.ch);
                x += 1;
            }
            let w = (x - start) as f32 * cw;
            if !run.trim().is_empty() {
                c.text(
                    &utf16(&run),
                    style,
                    Rect::new(cx, ry, w + 2.0 * cw, ch),
                    color,
                );
            }
            self.decorate(c, cell.attr.flags, cx, ry, w, color);
        }
    }

    /// A rectangle with its edges on device pixels, so neighbouring cells meet without a seam.
    fn snapped(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        let s = self.scale.max(0.5);
        let snap = |v: f32| (v * s).round() / s;
        let (x0, y0) = (snap(x), snap(y));
        Rect::new(x0, y0, snap(x + w) - x0, snap(y + h) - y0)
    }

    fn decorate(&self, c: &mut Canvas<'_>, flags: u8, x: f32, y: f32, w: f32, color: Color) {
        if flags & UNDERLINE != 0 {
            let uy = y + self.cell_h - 2.5;
            c.line((x, uy), (x + w, uy), color, 1.0);
        }
        if flags & STRIKE != 0 {
            let sy = y + self.cell_h / 2.0;
            c.line((x, sy), (x + w, sy), color, 1.0);
        }
    }

    fn draw_scroll_hint(&self, c: &mut Canvas<'_>, p: Rect, t: &Tab) {
        // A slim position bar on the right edge and a "back to now" chip.
        let total = t.term.total_lines() as f32;
        let view = self.rows as f32;
        let first = (t.term.scrollback.len() - t.offset.min(t.term.scrollback.len())) as f32;
        let track = Rect::new(p.right() - 8.0, p.y + 8.0, 3.0, p.h - 16.0);
        let h = (track.h * view / total).max(24.0);
        let y = track.y + (track.h - h) * first / (total - view).max(1.0);
        c.fill_round_rect(Rect::new(track.x, y, track.w, h), 1.5, MUTED);
        let chip = Rect::new(p.right() - 190.0, p.bottom() - 40.0, 170.0, 28.0);
        c.fill_round_rect(chip, 14.0, MENU);
        c.stroke_round_rect(chip.inset(0.5, 0.5), 13.5, wt::BORDER, 1.0);
        c.text(
            &utf16(&format!("{} lines back  ·  Shift+End", t.offset)),
            &self.ui,
            chip.inset(14.0, 0.0),
            MUTED,
        );
    }

    fn window_title(&self) -> String {
        match self.tabs.get(self.active) {
            Some(t) => format!("{} — Terminal", t.title(&self.profiles)),
            None => "Terminal".into(),
        }
    }
}

/// VT input for a key that does not produce a character (arrows, function keys), with the
/// xterm modifier encoding.
fn key_sequence(vk: u16, shift: bool, alt: bool, ctrl: bool, app_cursor: bool) -> Option<Vec<u8>> {
    let m = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let letter = |l: char| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{l}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{l}").into_bytes()
        } else {
            format!("\x1b[{l}").into_bytes()
        })
    };
    let tilde = |n: u8| {
        Some(if m > 1 {
            format!("\x1b[{n};{m}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        })
    };
    let ss3 = |l: char| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{l}").into_bytes()
        } else {
            format!("\x1bO{l}").into_bytes()
        })
    };
    match vk {
        0x26 => letter('A'),
        0x28 => letter('B'),
        0x27 => letter('C'),
        0x25 => letter('D'),
        0x24 => letter('H'),
        0x23 => letter('F'),
        0x2D => tilde(2),
        0x2E => tilde(3),
        0x21 => tilde(5),
        0x22 => tilde(6),
        0x70 => ss3('P'),
        0x71 => ss3('Q'),
        0x72 => ss3('R'),
        0x73 => ss3('S'),
        0x74 => tilde(15),
        0x75 => tilde(17),
        0x76 => tilde(18),
        0x77 => tilde(19),
        0x78 => tilde(20),
        0x79 => tilde(21),
        0x7A => tilde(23),
        0x7B => tilde(24),
        _ => None,
    }
}

struct App {
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
    /// The first half of a character outside the BMP, from `WM_CHAR`.
    surrogate: Option<u16>,
    /// The next `WM_CHAR` belongs to a key already handled in `WM_KEYDOWN`.
    skip_char: bool,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    start_profile: usize,
    start_command: Option<String>,
    /// Size of a snapshot, in DIPs.
    snap_size: (f32, f32),
    /// When output was last read, and whether what came since waits for the next frame.
    read_at: Option<Instant>,
    waiting: bool,
}

impl App {
    fn size(&self, win: Win) -> (f32, f32) {
        if self.model.snapshot.is_some() {
            return self.snap_size;
        }
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    fn refresh(&mut self, win: Win) {
        let title = self.model.window_title();
        if title != self.model.last_title {
            win.set_title(&title);
            self.model.last_title = title;
        }
        win.invalidate();
    }

    /// Reads what the program in a tab wrote, and has what it changed drawn.
    fn output(&mut self, win: Win, id: usize) {
        let change = self.model.on_output(id);
        if change == Change::Nothing {
            return;
        }
        let title = self.model.window_title();
        match change {
            Change::Rows(a, b) if title == self.model.last_title => {
                let r = self.model.rows_area(self.size(win), a, b);
                let d = win.dpi();
                win.invalidate_rect(PxRect {
                    left: dpi::to_px(r.x, d),
                    top: dpi::to_px(r.y, d) - 1,
                    right: dpi::to_px(r.right(), d),
                    bottom: dpi::to_px(r.bottom(), d) + 1,
                });
            }
            _ => self.refresh(win),
        }
    }

    /// Where the window's frame is: resize edges at the top, the caption buttons, the tabs
    /// (client), and the free title bar (caption: drag, double-click, window menu).
    fn hit_test(&self, win: Win, m: &Msg) -> Option<isize> {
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
        if y >= TAB_H {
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
        self.model.scale = win.dpi() as f32 / 96.0;
        let App { model, surface, .. } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let d = win.dpi();
        let r = win.paint_part(|px| {
            let part = Rect::new(
                dpi::to_dips(px.left, d),
                dpi::to_dips(px.top, d),
                dpi::to_dips(px.width(), d),
                dpi::to_dips(px.height(), d),
            );
            surface.draw_part(
                &model.renderer,
                (part.w > 0.0).then_some(part),
                |c, area| model.draw(c, size, area),
            )
        });
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn set_font(&mut self, win: Win, size: f32) {
        if self.model.set_font(size).is_ok() {
            let s = self.size(win);
            self.model.resize_grid(s);
            win.invalidate();
        }
    }

    fn profile_menu(&mut self, win: Win) {
        if self.menu.is_none() {
            self.menu = create_menu().ok();
        }
        let Some((w, _, mailbox)) = &self.menu else {
            return;
        };
        let mut entries = vec![menu::Entry::Header("New tab".into())];
        for (i, p) in self.model.profiles.iter().enumerate() {
            entries.push(menu::Entry::Item {
                id: i + 1,
                glyph: profile_glyph(&self.model.profiles, i),
                label: format!("{}    Ctrl+Shift+{}", p.name, i + 1),
                danger: false,
            });
        }
        let size = self.size(win);
        let r = self.model.profiles_rect(size);
        let d = win.dpi();
        let at = win.client_to_screen(dpi::to_px(r.x, d), dpi::to_px(r.bottom() + 4.0, d));
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
    }

    fn new_tab(&mut self, win: Win, profile: usize) {
        self.model.open_tab(win, profile, None);
        self.refresh(win);
    }

    /// Ctrl and Shift shortcuts of the window itself; true when handled.
    fn shortcut(&mut self, win: Win, vk: u16, ctrl: bool, shift: bool) -> bool {
        if !ctrl {
            if shift {
                let t = self.model.tabs.get_mut(self.model.active);
                if let Some(t) = t {
                    let page = self.model.rows.saturating_sub(1).max(1);
                    let max = t.term.scrollback.len();
                    match vk {
                        0x21 => t.offset = (t.offset + page).min(max),
                        0x22 => t.offset = t.offset.saturating_sub(page),
                        0x23 if t.offset > 0 => t.offset = 0,
                        _ => return false,
                    }
                    win.invalidate();
                    return true;
                }
            }
            return false;
        }
        match (vk, shift) {
            (0x54, true) => self.new_tab(win, 0),
            (0x31..=0x39, true) => self.new_tab(win, (vk - 0x31) as usize),
            (0x57, true) => {
                let a = self.model.active;
                self.model.close_tab(win, a);
                self.refresh(win);
            }
            (0x09, _) => {
                let n = self.model.tabs.len();
                if n > 1 {
                    let a = self.model.active;
                    self.model
                        .switch(if shift { (a + n - 1) % n } else { (a + 1) % n });
                    self.refresh(win);
                }
            }
            (0x43, true) => {
                self.model.copy(win);
                win.invalidate();
            }
            (0x43, false) => {
                if !self.model.copy(win) {
                    return false; // Ctrl+C goes to the shell
                }
                win.invalidate();
            }
            (0x56, _) => {
                self.model.paste(win);
                win.invalidate();
            }
            (0xBB | 0x6B, _) => self.set_font(win, self.model.font_size + 1.0),
            (0xBD | 0x6D, _) => self.set_font(win, self.model.font_size - 1.0),
            (0x30 | 0x60, false) => self.set_font(win, DEFAULT_FONT),
            _ => return false,
        }
        true
    }

    fn key_down(&mut self, win: Win, vk: u16) -> bool {
        let ctrl = msg::key_down(VK_CONTROL);
        let shift = msg::key_down(VK_SHIFT);
        let alt = msg::key_down(VK_MENU);
        if self.shortcut(win, vk, ctrl, shift) {
            self.skip_char = true;
            return true;
        }
        let Some(t) = self.model.tabs.get(self.model.active) else {
            return false;
        };
        if t.exited {
            if vk == VK_RETURN.0 {
                let a = self.model.active;
                self.model.close_tab(win, a);
                self.refresh(win);
                self.skip_char = true;
                return true;
            }
            return false;
        }
        let app_cursor = t.term.app_cursor;
        let bytes: Option<Vec<u8>> = match vk {
            0x08 => Some(if ctrl { vec![0x08] } else { vec![0x7f] }),
            0x1B => Some(vec![0x1b]),
            0x09 if shift => Some(b"\x1b[Z".to_vec()),
            0x0D if alt => Some(b"\x1b\r".to_vec()),
            // Ctrl+Space: NUL (PowerShell's completion menu).
            0x20 if ctrl => Some(vec![0]),
            _ => key_sequence(vk, shift, alt, ctrl, app_cursor),
        };
        match bytes {
            Some(b) => {
                self.skip_char = matches!(vk, 0x08 | 0x1B | 0x09 | 0x0D | 0x20);
                if self.model.send(&b) {
                    win.invalidate();
                }
                true
            }
            None => false,
        }
    }

    fn on_char(&mut self, win: Win, unit: u16, alt: bool) {
        if std::mem::take(&mut self.skip_char) {
            return;
        }
        let ch = if (0xD800..0xDC00).contains(&unit) {
            self.surrogate = Some(unit);
            return;
        } else if (0xDC00..0xE000).contains(&unit) {
            let Some(hi) = self.surrogate.take() else {
                return;
            };
            char::decode_utf16([hi, unit]).next().and_then(Result::ok)
        } else {
            char::from_u32(u32::from(unit))
        };
        let Some(ch) = ch else { return };
        let mut buf = [0u8; 4];
        let mut bytes = Vec::with_capacity(5);
        if alt {
            bytes.push(0x1b);
        }
        bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        if self.model.send(&bytes) {
            win.invalidate();
        }
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.model.opaque = !crow_ui::glass::dress(win);
                win.invalidate();
                Some(0)
            }
            WM_CREATE => {
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                if self.model.snapshot.is_none() && !crow_ui::glass::dress(win) {
                    self.model.opaque = true;
                }
                self.surface = Some(Surface::new(win, Backend::Software));
                // The title bar is ours: tabs and caption buttons in one row.
                if self.model.snapshot.is_none() {
                    win.set_custom_caption();
                }
                let size = self.size(win);
                self.model.resize_grid(size);
                let (p, cmd) = (self.start_profile, self.start_command.take());
                self.model.open_tab(win, p, cmd);
                self.refresh(win);
                if self.model.snapshot.is_some() {
                    let ms = std::env::var("CROWSHELL_SNAPSHOT_MS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(2500);
                    win.set_timer(TIMER_SNAPSHOT, ms);
                    if std::env::var_os("CROWSHELL_SNAPSHOT_RESIZE").is_some() {
                        win.set_timer(TIMER_RESIZE, ms * 2 / 3);
                    }
                }
                Some(0)
            }
            MSG_PTY => {
                // Read later, it is not announced again until then.
                if self.waiting {
                    return Some(0);
                }
                let frame = std::time::Duration::from_millis(u64::from(FRAME_MS));
                if self.read_at.is_some_and(|t| t.elapsed() < frame) {
                    self.waiting = true;
                    win.set_timer(TIMER_OUTPUT, FRAME_MS);
                    return Some(0);
                }
                self.read_at = Some(Instant::now());
                self.output(win, m.wparam);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_OUTPUT => {
                win.kill_timer(TIMER_OUTPUT);
                self.waiting = false;
                self.read_at = Some(Instant::now());
                let tabs: Vec<usize> = self.model.tabs.iter().map(|t| t.id).collect();
                for id in tabs {
                    self.output(win, id);
                }
                Some(0)
            }
            // CROWSHELL_SNAPSHOT_RESIZE=700x420: the window changes size while the program
            // runs.
            WM_TIMER if m.wparam == TIMER_RESIZE => {
                win.kill_timer(TIMER_RESIZE);
                let to = std::env::var("CROWSHELL_SNAPSHOT_RESIZE").ok();
                let to = to.as_deref().and_then(|t| t.split_once('x'));
                if let Some((w, h)) = to
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                {
                    self.model.resize_grid((w, h));
                    self.snap_size = (w, h);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SNAPSHOT => {
                win.kill_timer(TIMER_SNAPSHOT);
                if let Some(path) = self.model.snapshot.clone() {
                    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or_else(dpi::system_dpi);
                    let size = self.snap_size;
                    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
                    self.model.scale = d as f32 / 96.0;
                    let model = &self.model;
                    match model.renderer.snapshot(w, h, d, &path, |c| {
                        model.draw(c, size, Rect::new(0.0, 0.0, size.0, size.1))
                    }) {
                        Ok(()) => println!("terminal snapshot {path}"),
                        Err(e) => eprintln!("snapshot failed: {e}"),
                    }
                }
                win.close();
                Some(0)
            }
            WM_NCHITTEST if self.model.snapshot.is_none() => self.hit_test(win, &m),
            WM_NCMOUSEMOVE => {
                let h = caption_hit(m.wparam as isize);
                if h.is_some() {
                    win.track_mouse_leave_nonclient();
                }
                if h != self.model.hover {
                    self.model.hover = h;
                    win.invalidate();
                }
                h.map(|_| 0)
            }
            WM_NCMOUSELEAVE => {
                if matches!(
                    self.model.hover,
                    Some(Hit::Minimize | Hit::Maximize | Hit::CloseWindow)
                ) {
                    self.model.hover = None;
                    win.invalidate();
                }
                Some(0)
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => caption_hit(m.wparam as isize).map(|_| 0),
            WM_NCLBUTTONUP => match caption_hit(m.wparam as isize) {
                Some(Hit::Minimize) => {
                    win.post(WM_SYSCOMMAND, SC_MINIMIZE, 0);
                    Some(0)
                }
                Some(Hit::Maximize) => {
                    let cmd = if win.hwnd().is_maximized() {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    };
                    win.post(WM_SYSCOMMAND, cmd, 0);
                    Some(0)
                }
                Some(_) => {
                    win.close();
                    Some(0)
                }
                None => None,
            },
            WM_ERASEBKGND => Some(1),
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
                // Told to the program once the size settles: each size makes it paint its
                // whole screen again, and what is on its way for the last one is wrong.
                win.set_timer(TIMER_FIT, FIT_MS);
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_FIT => {
                win.kill_timer(TIMER_FIT);
                let size = self.size(win);
                self.model.resize_grid(size);
                win.invalidate();
                Some(0)
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
                Some(0)
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                self.model.focused = m.id == WM_SETFOCUS;
                win.invalidate();
                None
            }
            WM_KEYDOWN => self.key_down(win, m.vkey()).then_some(0),
            WM_SYSKEYDOWN => {
                // Alt+arrows and friends go to the shell; Alt+F4 and the rest stay Windows'.
                let vk = m.vkey();
                if matches!(vk, 0x21..=0x28 | 0x2D | 0x2E) && self.key_down(win, vk) {
                    return Some(0);
                }
                None
            }
            WM_CHAR => {
                self.on_char(win, m.wparam as u16, false);
                Some(0)
            }
            WM_SYSCHAR => {
                let unit = m.wparam as u16;
                if unit == u16::from(b' ') {
                    return None; // the window menu
                }
                self.on_char(win, unit, true);
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let size = self.size(win);
                let (x, y) = Self::point(win, &m);
                if self.model.selecting {
                    if let (Some(at), Some((a, _))) =
                        (self.model.cell_at(size, x, y), self.model.selection)
                    {
                        self.model.selection = Some((a, at));
                        win.invalidate();
                    }
                    return Some(0);
                }
                let hit = self.model.hit(size, x, y);
                if hit != self.model.hover {
                    self.model.hover = hit;
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let size = self.size(win);
                let (x, y) = Self::point(win, &m);
                match self.model.hit(size, x, y) {
                    Some(Hit::Tab(i)) => {
                        self.model.switch(i);
                        self.refresh(win);
                    }
                    Some(Hit::Close(i)) => {
                        self.model.close_tab(win, i);
                        self.refresh(win);
                    }
                    Some(Hit::New) => self.new_tab(win, 0),
                    Some(Hit::Profiles) => self.profile_menu(win),
                    Some(Hit::Grid) => {
                        if let Some(at) = self.model.cell_at(size, x, y) {
                            self.model.selection = Some((at, at));
                            self.model.selecting = true;
                            win.set_capture();
                            win.invalidate();
                        }
                    }
                    // Caption buttons arrive as non-client messages.
                    Some(Hit::Minimize | Hit::Maximize | Hit::CloseWindow) | None => {}
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                if self.model.selecting {
                    self.model.selecting = false;
                    win.release_capture();
                    if let Some((a, b)) = self.model.selection
                        && a == b
                    {
                        self.model.selection = None;
                    }
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONDBLCLK => {
                let size = self.size(win);
                let (x, y) = Self::point(win, &m);
                if self.model.hit(size, x, y) == Some(Hit::Grid)
                    && let Some(at) = self.model.cell_at(size, x, y)
                {
                    self.model.select_word(at);
                    win.invalidate();
                } else if y < TAB_H && self.model.hit(size, x, y).is_none() {
                    self.new_tab(win, 0);
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                let size = self.size(win);
                let (x, y) = Self::point(win, &m);
                if self.model.hit(size, x, y) == Some(Hit::Grid) {
                    if !self.model.copy(win) {
                        self.model.paste(win);
                    }
                    win.invalidate();
                }
                Some(0)
            }
            WM_MBUTTONUP => {
                let size = self.size(win);
                let (x, y) = Self::point(win, &m);
                if let Some(Hit::Tab(i) | Hit::Close(i)) = self.model.hit(size, x, y) {
                    self.model.close_tab(win, i);
                    self.refresh(win);
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let notches = m.wheel_delta() as f32 / 120.0;
                if msg::key_down(VK_CONTROL) {
                    self.set_font(win, self.model.font_size + notches.signum());
                    return Some(0);
                }
                let lines = (notches.abs() * 3.0).round().max(1.0) as usize;
                let up = notches > 0.0;
                let active = self.model.active;
                let Some(t) = self.model.tabs.get_mut(active) else {
                    return Some(0);
                };
                let before = t.offset;
                if t.term.alt_screen() {
                    // Full-screen programs scroll with the arrow keys.
                    let seq: &[u8] = match (up, t.term.app_cursor) {
                        (true, true) => b"\x1bOA",
                        (true, false) => b"\x1b[A",
                        (false, true) => b"\x1bOB",
                        (false, false) => b"\x1b[B",
                    };
                    let bytes = seq.repeat(lines);
                    if self.model.send(&bytes) {
                        win.invalidate();
                    }
                    return Some(0);
                } else if up {
                    t.offset = (t.offset + lines).min(t.term.scrollback.len());
                } else {
                    t.offset = t.offset.saturating_sub(lines);
                }
                if self.model.tabs.get(active).map(|t| t.offset) != Some(before) {
                    win.invalidate();
                }
                Some(0)
            }
            menu::PICKED => {
                if m.wparam >= 1 {
                    self.new_tab(win, m.wparam - 1);
                }
                Some(0)
            }
            WM_DESTROY => {
                self.model.tabs.clear();
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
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

fn create_menu() -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    use crow_win32::WindowKind;
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "Terminal menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(menu::Menu::new(mailbox.clone())?))?;
    Ok((window, class, mailbox))
}

fn run(
    profile: Option<String>,
    cwd: Option<String>,
    snapshot: Option<(String, Option<String>)>,
) -> crow_win32::Result<()> {
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Terminal".into(),
        kind: Default::default(),
        width_dips: 1000.0,
        height_dips: 640.0,
        no_redirection_bitmap: false,
    };
    let (snap_path, snap_cmd) = match snapshot {
        Some((p, c)) => (Some(p), c),
        None => (None, None),
    };
    let model = Model::new(snap_path.clone(), cwd)?;
    let start_profile = profile
        .and_then(|p| {
            let p = p.to_lowercase();
            model.profiles.iter().position(|x| match p.as_str() {
                "pwsh" => x.name == "PowerShell",
                "powershell" => x.name == "Windows PowerShell",
                "cmd" => x.name == "Command Prompt",
                "bash" => x.name == "Git Bash",
                "wsl" => x.command.starts_with("wsl.exe"),
                // A WSL distribution by its name, or any profile by its full name.
                other => x.name.eq_ignore_ascii_case(other),
            })
        })
        .unwrap_or(0);
    let app = App {
        model,
        surface: None,
        tracking: false,
        surrogate: None,
        skip_char: false,
        menu: None,
        start_profile,
        start_command: snap_cmd,
        snap_size: SNAPSHOT_SIZE,
        read_at: None,
        waiting: false,
    };
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing; without one, not at all.
    // Snapshots never show the window.
    let test_area = if snap_path.is_none() {
        match crow_win32::monitor::test_area() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                return Ok(());
            }
        }
    } else {
        None
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    if snap_path.is_none() {
        match test_area {
            Some(area) => window.show_inactive_in(area),
            None => window.show(),
        }
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [flag, path, rest @ ..] if flag == "--snapshot" => {
            let cmd = (!rest.is_empty()).then(|| rest.join(" "));
            run(None, None, Some((path.clone(), cmd)))
        }
        _ => {
            let mut profile = None;
            let mut cwd = None;
            let mut it = args.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--cwd" => cwd = it.next().cloned(),
                    "-h" | "--help" => {
                        eprintln!(
                            "usage: crowshell-terminal [pwsh|powershell|cmd] [--cwd DIR]\n       \
                             crowshell-terminal --snapshot out.png [command line]"
                        );
                        return ExitCode::from(2);
                    }
                    other => profile = Some(other.to_string()),
                }
            }
            run(profile, cwd, None)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}
