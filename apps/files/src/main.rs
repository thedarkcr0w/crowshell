//! CrowShell Files: a native file browser (spec §6, File Explorer replacement, standalone).
//!
//! A Mica window with a sidebar (home, known folders, drives with free space), back / forward /
//! up / refresh, a clickable breadcrumb path, a filter field, and a sortable details list with
//! the shell's own icons and type names. Double-click or Enter opens files with their default
//! app and enters folders. The folder is read again on F5 and whenever the window is activated.
//!
//! ```text
//! crowshell-files [folder]                   # open the window
//! crowshell-files --snapshot out.png [folder] # render offscreen to a PNG and exit
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod listing;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Pixels, Rect, Renderer, Surface, TextStyle,
};
use crow_win32::dwm::{self, Backdrop};
use crow_win32::files::{self, Known};
use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi};

use listing::{Entry, Sort};

const CLASS: &str = "CrowShell.Files";

// Lucent tokens (kept in step with apps/shell/src/theme.rs until a shared theme crate exists).
const FONT: &str = "Segoe UI Variable Text";
const FONT_ICONS: &str = "Segoe Fluent Icons";
const TEXT: Color = Color::rgba(245, 245, 247, 1.0);
const MUTED: Color = Color::rgba(235, 235, 245, 0.62);
const FAINT: Color = Color::rgba(235, 235, 245, 0.34);
const CARD: Color = Color::rgba(255, 255, 255, 0.06);
const CARD_HOVER: Color = Color::rgba(255, 255, 255, 0.10);
const SELECTED: Color = Color::rgba(10, 132, 255, 0.28);
const BORDER: Color = Color::rgba(255, 255, 255, 0.10);
const ACCENT: Color = Color::rgba(10, 132, 255, 1.0);
const RED: Color = Color::rgba(255, 69, 58, 1.0);
const BASE_OPAQUE: Color = Color::rgba(28, 28, 32, 1.0);
const BASE_MICA: Color = Color::rgba(20, 20, 24, 0.35);
const SIDEBAR_TINT: Color = Color::rgba(0, 0, 0, 0.18);

// Layout, DIPs.
const SIDEBAR_W: f32 = 232.0;
const M: f32 = 16.0;
const BAR_Y: f32 = 12.0;
const BAR_H: f32 = 36.0;
const COLS_Y: f32 = BAR_Y + BAR_H + 14.0;
const COLS_H: f32 = 30.0;
const ROW_H: f32 = 32.0;
const STATUS_H: f32 = 36.0;
const SIDE_ROW: f32 = 34.0;
const ICON: f32 = 20.0;
const COL_DATE: f32 = 170.0;
const COL_TYPE: f32 = 170.0;
const COL_SIZE: f32 = 100.0;
const SEARCH_W: f32 = 230.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Nav {
    Back,
    Forward,
    Up,
    Refresh,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Side(usize),
    Nav(Nav),
    Crumb(usize),
    Column(Sort),
    Row(usize),
}

struct Place {
    glyph: char,
    label: String,
    path: PathBuf,
    /// (free, total) bytes for drives.
    space: Option<(u64, u64)>,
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
    crumb: TextStyle,
    search: TextStyle,
    col: TextStyle,
    col_r: TextStyle,
    cell: TextStyle,
    cell_r: TextStyle,
    status: TextStyle,
    empty: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Model {
    renderer: Renderer,
    st: Styles,
    sidebar: Vec<SideLine>,
    cwd: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Vec<Entry>,
    error: Option<String>,
    view: Vec<usize>,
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
}

/// Files whose icon depends on the file itself, not just its extension.
const OWN_ICON: &[&str] = &["exe", "lnk", "ico", "url", "msi", "appref-ms", "scr", "cpl"];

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
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            side: r.text_style(FONT, 12.5, N, Align::Leading)?,
            side_head: r.text_style(FONT, 11.0, S, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            crumb: r.text_style(FONT, 12.5, N, Align::Leading)?,
            search: r.text_style(FONT, 12.5, N, Align::Leading)?,
            col: r.text_style(FONT, 11.5, S, Align::Leading)?,
            col_r: r.text_style(FONT, 11.5, S, Align::Trailing)?,
            cell: r.text_style(FONT, 12.5, N, Align::Leading)?,
            cell_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
            status: r.text_style(FONT, 11.5, N, Align::Leading)?,
            empty: r.text_style(FONT, 13.0, N, Align::Center)?,
        };
        let mut m = Self {
            renderer: r,
            st,
            sidebar: Vec::new(),
            cwd: PathBuf::new(),
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            error: None,
            view: Vec::new(),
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
        };
        m.build_sidebar();
        m.open_dir(start, false);
        Ok(m)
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
                }));
            }
        }
        s.push(SideLine::Header("This PC"));
        for d in files::drives() {
            let letter = d.root.trim_end_matches('\\').to_string();
            let label = if d.label.is_empty() {
                format!("Local Disk ({letter})")
            } else {
                format!("{} ({letter})", d.label)
            };
            s.push(SideLine::Place(Place {
                glyph: '\u{EDA2}',
                label,
                path: d.root.into(),
                space: d.free.zip(d.total),
            }));
        }
        self.sidebar = s;
    }

    /// Reads `dir` and shows it; `record` pushes the current folder on the back stack.
    fn open_dir(&mut self, dir: PathBuf, record: bool) {
        match listing::read(&dir, false) {
            Ok(entries) => {
                if record && !self.cwd.as_os_str().is_empty() && self.cwd != dir {
                    self.back.push(core::mem::take(&mut self.cwd));
                    self.forward.clear();
                }
                self.cwd = dir;
                self.entries = entries;
                self.error = None;
            }
            Err(e) => {
                if self.cwd.as_os_str().is_empty() {
                    self.cwd = dir;
                    self.entries.clear();
                }
                self.error = Some(format!("Can't open this folder: {e}"));
            }
        }
        self.query.clear();
        self.selected = None;
        self.scroll = 0.0;
        self.refresh_view();
    }

    fn reload(&mut self) {
        let keep = self.selected_entry().map(|e| e.path.clone());
        if let Ok(entries) = listing::read(&self.cwd, false) {
            self.entries = entries;
            self.error = None;
        }
        self.refresh_view();
        self.selected =
            keep.and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
    }

    fn type_text(&self, e: &Entry) -> String {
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

    fn refresh_view(&mut self) {
        // Type names come from the shell once per extension.
        for e in &self.entries {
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
        self.view = listing::view(
            &self.entries,
            &self.query,
            self.sort,
            self.descending,
            |e| {
                if e.is_dir {
                    "File folder".into()
                } else {
                    types.get(&e.ext()).cloned().unwrap_or_default()
                }
            },
        );
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.selected
            .and_then(|k| self.view.get(k))
            .map(|&i| &self.entries[i])
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            let cur = core::mem::take(&mut self.cwd);
            self.forward.push(cur);
            self.open_dir(p, false);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            let cur = core::mem::take(&mut self.cwd);
            self.back.push(cur);
            self.open_dir(p, false);
        }
    }

    fn go_up(&mut self) {
        if let Some(parent) = self.cwd.parent().map(Path::to_path_buf) {
            self.open_dir(parent, true);
        }
    }

    /// Opens the selected entry: folders in place, files with their default app.
    fn activate(&mut self) -> Option<String> {
        let e = self.selected_entry()?.clone();
        if e.is_dir {
            self.open_dir(e.path, true);
            None
        } else {
            crow_win32::shell::open(&e.path.to_string_lossy())
                .err()
                .map(|err| format!("Can't open {}: {}", e.name, err.message()))
        }
    }

    // --- geometry -------------------------------------------------------------------------

    fn main_x(&self) -> f32 {
        SIDEBAR_W + M
    }

    fn table(&self, size: (f32, f32)) -> Rect {
        let x = self.main_x();
        Rect::new(
            x,
            COLS_Y + COLS_H,
            size.0 - x - M,
            (size.1 - COLS_Y - COLS_H - STATUS_H).max(0.0),
        )
    }

    fn max_scroll(&self, size: (f32, f32)) -> f32 {
        (self.view.len() as f32 * ROW_H - self.table(size).h).max(0.0)
    }

    fn columns(&self, size: (f32, f32)) -> [(Sort, Rect); 4] {
        let x = self.main_x();
        let right = size.0 - M;
        let x_size = right - COL_SIZE;
        let x_type = x_size - COL_TYPE;
        let x_date = x_type - COL_DATE;
        [
            (Sort::Name, Rect::new(x, COLS_Y, x_date - x, COLS_H)),
            (Sort::Modified, Rect::new(x_date, COLS_Y, COL_DATE, COLS_H)),
            (Sort::Type, Rect::new(x_type, COLS_Y, COL_TYPE, COLS_H)),
            (Sort::Size, Rect::new(x_size, COLS_Y, COL_SIZE, COLS_H)),
        ]
    }

    fn nav_buttons(&self) -> [(Nav, Rect); 4] {
        let x = self.main_x();
        let b = |i: f32| Rect::new(x + i * 40.0, BAR_Y, BAR_H, BAR_H);
        [
            (Nav::Back, b(0.0)),
            (Nav::Forward, b(1.0)),
            (Nav::Up, b(2.0)),
            (Nav::Refresh, b(3.0)),
        ]
    }

    fn path_field(&self, size: (f32, f32)) -> Rect {
        let x = self.main_x() + 4.0 * 40.0 + 4.0;
        Rect::new(x, BAR_Y, size.0 - M - SEARCH_W - 10.0 - x, BAR_H)
    }

    fn search_field(&self, size: (f32, f32)) -> Rect {
        Rect::new(size.0 - M - SEARCH_W, BAR_Y, SEARCH_W, BAR_H)
    }

    /// Breadcrumb segments (label, path, rect), dropping leading segments that do not fit.
    fn crumbs(&self, size: (f32, f32)) -> Vec<(String, PathBuf, Rect)> {
        let field = self.path_field(size);
        let mut parts: Vec<(String, PathBuf)> = Vec::new();
        let mut acc = PathBuf::new();
        for c in self.cwd.components() {
            acc.push(c.as_os_str());
            let label = match c {
                std::path::Component::Prefix(p) => p.as_os_str().to_string_lossy().into_owned(),
                std::path::Component::RootDir => continue,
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

    fn side_rows(&self) -> Vec<Rect> {
        let mut y = BAR_Y;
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

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if x < SIDEBAR_W {
            return self
                .side_rows()
                .iter()
                .zip(&self.sidebar)
                .position(|(r, l)| matches!(l, SideLine::Place(_)) && r.contains(x, y))
                .map(Hit::Side);
        }
        if let Some((n, _)) = self.nav_buttons().iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Nav(*n));
        }
        if let Some(i) = self
            .crumbs(size)
            .iter()
            .position(|(_, _, r)| r.contains(x, y))
        {
            return Some(Hit::Crumb(i));
        }
        if let Some((s, _)) = self.columns(size).iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Column(*s));
        }
        let t = self.table(size);
        if t.contains(x, y) {
            let i = ((y - t.y + self.scroll) / ROW_H) as usize;
            return (i < self.view.len()).then_some(Hit::Row(i));
        }
        None
    }

    fn visible(&self, size: (f32, f32)) -> core::ops::Range<usize> {
        let t = self.table(size);
        let first = (self.scroll / ROW_H) as usize;
        let n = (t.h / ROW_H) as usize + 2;
        first.min(self.view.len())..(first + n).min(self.view.len())
    }

    fn ensure_icons(&mut self, size: (f32, f32), d: u32) {
        let px = dpi::to_px(ICON, d).max(16) as u32;
        if px != self.icon_px {
            self.icons.clear();
            self.icon_px = px;
        }
        let wanted: Vec<(String, String)> = self
            .visible(size)
            .map(|k| &self.entries[self.view[k]])
            .map(|e| (icon_key(e), e.path.to_string_lossy().into_owned()))
            .collect();
        for (key, path) in wanted {
            if !self.icons.contains_key(&key) {
                let img = files::icon(&path, px).and_then(|b| {
                    self.renderer
                        .image_from_pixels(
                            &Pixels {
                                width: b.width,
                                height: b.height,
                                data: b.data,
                            },
                            dpi::BASE_DPI as f32 * b.width as f32 / ICON,
                        )
                        .ok()
                });
                self.icons.insert(key, img);
            }
        }
    }

    // --- drawing --------------------------------------------------------------------------

    fn draw(&self, c: &mut Canvas<'_>) {
        let size = c.size();
        let (w, h) = size;
        c.clear(Color::TRANSPARENT);
        c.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            if self.opaque { BASE_OPAQUE } else { BASE_MICA },
        );
        c.fill_rect(Rect::new(0.0, 0.0, SIDEBAR_W, h), SIDEBAR_TINT);
        self.draw_sidebar(c);
        self.draw_toolbar(c, size);

        // Column headers.
        for (sort, r) in self.columns(size) {
            if self.hover == Some(Hit::Column(sort)) {
                c.fill_round_rect(r.inset(0.0, 2.0), 8.0, CARD);
            }
            let name = match sort {
                Sort::Name => "Name",
                Sort::Modified => "Date modified",
                Sort::Type => "Type",
                Sort::Size => "Size",
            };
            let arrow = match (self.sort == sort, self.descending) {
                (true, true) => " \u{2193}",
                (true, false) => " \u{2191}",
                _ => "",
            };
            let t = utf16(&format!("{name}{arrow}"));
            let color = if self.sort == sort { TEXT } else { MUTED };
            match sort {
                Sort::Size => c.text(
                    &t,
                    &self.st.col_r,
                    Rect::new(r.x, r.y, r.w - 12.0, r.h),
                    color,
                ),
                _ => c.text(
                    &t,
                    &self.st.col,
                    Rect::new(r.x + 12.0, r.y, r.w - 12.0, r.h),
                    color,
                ),
            }
        }
        let t = self.table(size);
        c.fill_rect(Rect::new(t.x, t.y - 1.0, t.w, 1.0), BORDER);
        if let Some(err) = &self.error {
            c.text(&utf16(err), &self.st.empty, t, RED);
        } else if self.view.is_empty() {
            let msg = if self.query.is_empty() {
                "This folder is empty."
            } else {
                "No items match."
            };
            c.text(&utf16(msg), &self.st.empty, t, MUTED);
        } else {
            c.clip(t, |c| self.draw_rows(c, size));
        }
        self.draw_status(c, size);
    }

    fn draw_sidebar(&self, c: &mut Canvas<'_>) {
        for (i, (line, r)) in self.sidebar.iter().zip(self.side_rows()).enumerate() {
            match line {
                SideLine::Header(t) => {
                    c.text(
                        &utf16(t),
                        &self.st.side_head,
                        Rect::new(r.x + 10.0, r.y + 8.0, r.w, 22.0),
                        FAINT,
                    );
                }
                SideLine::Place(p) => {
                    let active = self.cwd == p.path;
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
                    c.text(
                        &utf16(&p.glyph.to_string()),
                        &self.st.glyph,
                        Rect::new(row.x + 8.0, row.y, 22.0, row.h),
                        TEXT,
                    );
                    c.text(
                        &utf16(&p.label),
                        &self.st.side,
                        Rect::new(row.x + 38.0, row.y, row.w - 44.0, row.h),
                        TEXT,
                    );
                    if let Some((free, total)) = p.space {
                        let bar = Rect::new(row.x + 38.0, row.y + row.h + 1.0, row.w - 52.0, 4.0);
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
        for (nav, r) in self.nav_buttons() {
            let enabled = match nav {
                Nav::Back => !self.back.is_empty(),
                Nav::Forward => !self.forward.is_empty(),
                Nav::Up => self.cwd.parent().is_some(),
                Nav::Refresh => true,
            };
            if enabled && self.hover == Some(Hit::Nav(nav)) {
                c.fill_round_rect(r, 9.0, CARD_HOVER);
            }
            let g = match nav {
                Nav::Back => '\u{E72B}',
                Nav::Forward => '\u{E72A}',
                Nav::Up => '\u{E74A}',
                Nav::Refresh => '\u{E72C}',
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
        c.stroke_round_rect(f.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        let crumbs = self.crumbs(size);
        for (i, (label, _, r)) in crumbs.iter().enumerate() {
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
        c.stroke_round_rect(s.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        c.stroke_ellipse(s.x + 17.0, s.y + 17.0, 5.5, 5.5, MUTED, 1.5);
        c.line(
            (s.x + 21.0, s.y + 21.0),
            (s.x + 24.5, s.y + 24.5),
            MUTED,
            1.6,
        );
        let tr = Rect::new(s.x + 32.0, s.y, s.w - 40.0, s.h);
        if self.query.is_empty() {
            let name = self
                .cwd
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.cwd.to_string_lossy().into_owned());
            c.text(
                &utf16(&format!("Filter {name}")),
                &self.st.search,
                tr,
                FAINT,
            );
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.st.search, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.st.search).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, s.y + 10.0, 1.5, 16.0), ACCENT);
        }
    }

    fn draw_rows(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let t = self.table(size);
        let cols = self.columns(size);
        for k in self.visible(size) {
            let e = &self.entries[self.view[k]];
            let y = t.y + k as f32 * ROW_H - self.scroll;
            let rr = Rect::new(t.x, y, t.w, ROW_H);
            if self.selected == Some(k) {
                c.fill_round_rect(rr.inset(0.0, 1.0), 8.0, SELECTED);
            } else if self.hover == Some(Hit::Row(k)) {
                c.fill_round_rect(rr.inset(0.0, 1.0), 8.0, CARD_HOVER);
            }
            let ir = Rect::new(rr.x + 10.0, y + (ROW_H - ICON) / 2.0, ICON, ICON);
            match self.icons.get(&icon_key(e)) {
                Some(Some(img)) => c.image(img, ir, 1.0),
                _ => {
                    let g = if e.is_dir { "\u{E8B7}" } else { "\u{E7C3}" };
                    c.text(&utf16(g), &self.st.glyph, ir, MUTED);
                }
            }
            let name_color = if e.hidden { MUTED } else { TEXT };
            c.text(
                &utf16(&e.name),
                &self.st.cell,
                Rect::new(ir.right() + 10.0, y, cols[1].1.x - ir.right() - 20.0, ROW_H),
                name_color,
            );
            let date = e
                .modified
                .and_then(crow_win32::clock::from_file_time)
                .map(|t| {
                    let mut s = t.date_short();
                    s.extend(utf16("  "));
                    s.extend(t.time_short());
                    s
                })
                .unwrap_or_default();
            c.text(
                &date,
                &self.st.cell,
                Rect::new(cols[1].1.x + 12.0, y, COL_DATE - 12.0, ROW_H),
                MUTED,
            );
            c.text(
                &utf16(&self.type_text(e)),
                &self.st.cell,
                Rect::new(cols[2].1.x + 12.0, y, COL_TYPE - 16.0, ROW_H),
                MUTED,
            );
            if let Some(sz) = e.size {
                c.text(
                    &utf16(&listing::size_text(sz)),
                    &self.st.cell_r,
                    Rect::new(cols[3].1.x, y, COL_SIZE - 12.0, ROW_H),
                    MUTED,
                );
            }
        }
    }

    fn draw_status(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let x = self.main_x();
        let y = h - STATUS_H;
        c.fill_rect(Rect::new(x, y, w - x - M, 1.0), BORDER);
        let mut parts = vec![match self.view.len() {
            1 => "1 item".to_string(),
            n => format!("{n} items"),
        }];
        if let Some(e) = self.selected_entry() {
            parts.push(match e.size {
                Some(s) => format!("{} selected, {}", e.name, listing::size_text(s)),
                None => format!("{} selected", e.name),
            });
        }
        if let Some((free, total)) = files::free_space(&self.cwd.to_string_lossy()) {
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

struct App {
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
    status_note: Option<String>,
}

impl App {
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

    fn paint(&mut self, win: Win) {
        let size = Self::size(win);
        self.model.ensure_icons(size, win.dpi());
        let App { model, surface, .. } = self;
        let Some(surface) = surface.as_mut() else {
            win.paint(|| ());
            return;
        };
        let r = win.paint(|| surface.draw(&model.renderer, |c| model.draw(c)));
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn select_step(&mut self, win: Win, delta: isize) {
        let m = &mut self.model;
        if m.view.is_empty() {
            return;
        }
        let next = match m.selected {
            Some(k) => (k as isize + delta).clamp(0, m.view.len() as isize - 1) as usize,
            None => 0,
        };
        m.selected = Some(next);
        let t = m.table(Self::size(win));
        let top = next as f32 * ROW_H;
        if top < m.scroll {
            m.scroll = top;
        } else if top + ROW_H > m.scroll + t.h {
            m.scroll = top + ROW_H - t.h;
        }
        win.invalidate();
    }

    fn navigate(&mut self, win: Win, f: impl FnOnce(&mut Model)) {
        f(&mut self.model);
        win.set_title(&self.window_title());
        win.invalidate();
    }

    fn window_title(&self) -> String {
        let name = self
            .model
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.model.cwd.to_string_lossy().into_owned());
        format!("{name} - Files")
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                if dwm::set_backdrop(win.hwnd(), Backdrop::Mica).is_err() {
                    self.model.opaque = true;
                }
                self.surface = Some(Surface::new(win, Backend::Software));
                win.set_title(&self.window_title());
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_SIZE => {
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
            WM_ACTIVATE => {
                // Coming back to the window: show changes made meanwhile.
                if (m.wparam & 0xFFFF) as u32 != WA_INACTIVE {
                    self.model.reload();
                    win.invalidate();
                }
                None
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let (x, y) = Self::point(win, &m);
                let hit = self.model.hit(Self::size(win), x, y);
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
            WM_MOUSEWHEEL => {
                let size = Self::size(win);
                let next = (self.model.scroll - m.wheel_delta() as f32 / 120.0 * ROW_H * 3.0)
                    .clamp(0.0, self.model.max_scroll(size));
                if next != self.model.scroll {
                    self.model.scroll = next;
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = Self::point(win, &m);
                let size = Self::size(win);
                match self.model.hit(size, x, y) {
                    Some(Hit::Side(i)) => {
                        if let Some(SideLine::Place(p)) = self.model.sidebar.get(i) {
                            let path = p.path.clone();
                            self.navigate(win, |m| m.open_dir(path, true));
                        }
                    }
                    Some(Hit::Nav(Nav::Back)) => self.navigate(win, Model::go_back),
                    Some(Hit::Nav(Nav::Forward)) => self.navigate(win, Model::go_forward),
                    Some(Hit::Nav(Nav::Up)) => self.navigate(win, Model::go_up),
                    Some(Hit::Nav(Nav::Refresh)) => self.navigate(win, Model::reload),
                    Some(Hit::Crumb(i)) => {
                        if let Some((_, p, _)) = self.model.crumbs(size).get(i) {
                            let p = p.clone();
                            self.navigate(win, |m| m.open_dir(p, true));
                        }
                    }
                    Some(Hit::Column(s)) => {
                        if self.model.sort == s {
                            self.model.descending = !self.model.descending;
                        } else {
                            self.model.sort = s;
                            self.model.descending = matches!(s, Sort::Modified | Sort::Size);
                        }
                        self.model.refresh_view();
                        win.invalidate();
                    }
                    Some(Hit::Row(k)) => {
                        self.model.selected = Some(k);
                        win.invalidate();
                    }
                    None => {}
                }
                Some(0)
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = Self::point(win, &m);
                if let Some(Hit::Row(k)) = self.model.hit(Self::size(win), x, y) {
                    self.model.selected = Some(k);
                    let mut note = None;
                    self.navigate(win, |m| note = m.activate());
                    self.status_note = note;
                    if let Some(n) = &self.status_note {
                        eprintln!("{n}");
                    }
                }
                Some(0)
            }
            WM_XBUTTONUP => {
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
                if k == VK_LEFT.0 {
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
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_DOWN.0 {
                    self.select_step(win, 1);
                } else if k == VK_UP.0 {
                    self.select_step(win, -1);
                } else if k == VK_NEXT.0 {
                    self.select_step(win, 15);
                } else if k == VK_PRIOR.0 {
                    self.select_step(win, -15);
                } else if k == VK_HOME.0 {
                    self.select_step(win, isize::MIN / 2);
                } else if k == VK_END.0 {
                    self.select_step(win, isize::MAX / 2);
                } else if k == VK_RETURN.0 {
                    let mut note = None;
                    self.navigate(win, |m| note = m.activate());
                    self.status_note = note;
                } else if k == VK_BACK.0 && self.model.query.is_empty() {
                    self.navigate(win, Model::go_up);
                } else if k == VK_F5.0 {
                    self.navigate(win, Model::reload);
                } else if k == VK_ESCAPE.0 {
                    self.model.query.clear();
                    self.model.refresh_view();
                    win.invalidate();
                } else {
                    return None;
                }
                Some(0)
            }
            WM_CHAR => {
                let ch = m.wparam as u32;
                match ch {
                    0x08 if !self.model.query.is_empty() => {
                        self.model.query.pop();
                    }
                    c if c >= 0x20 && c != 0x7F => {
                        if let Some(c) = char::from_u32(c) {
                            self.model.query.push(c);
                        }
                    }
                    _ => return Some(0),
                }
                self.model.selected = None;
                self.model.scroll = 0.0;
                self.model.refresh_view();
                win.invalidate();
                Some(0)
            }
            WM_DESTROY => {
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn start_folder(arg: Option<&String>) -> PathBuf {
    arg.map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| files::known_folder(Known::Profile).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("C:\\"))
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
            Some(path) => snapshot(path, start_folder(args.get(2))),
            None => {
                eprintln!("usage: crowshell-files --snapshot out.png [folder]");
                return ExitCode::from(2);
            }
        },
        _ => run(start_folder(args.first())),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(start: PathBuf) -> crow_win32::Result<()> {
    let class = WindowClass::register_with(CLASS, true)?;
    let opts = WindowOptions {
        title: "Files".into(),
        kind: Default::default(),
        width_dips: 1120.0,
        height_dips: 700.0,
        no_redirection_bitmap: false,
    };
    let app = App {
        model: Model::new(start)?,
        surface: None,
        tracking: false,
        status_note: None,
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing.
    match std::env::var("CROWSHELL_TEST_MONITOR")
        .ok()
        .filter(|v| v == "secondary")
        .and_then(|_| crow_win32::monitor::secondary())
    {
        Some(m) => window.show_inactive_in(m.work),
        None => window.show(),
    }
    msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Renders the window offscreen for design review.
fn snapshot(path: &str, start: PathBuf) -> crow_win32::Result<()> {
    let mut m = Model::new(start)?;
    m.opaque = true;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = (1120.0, 700.0);
    m.ensure_icons(size, d);
    if m.view.len() > 3 {
        m.selected = Some(2);
        m.hover = Some(Hit::Row(4));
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
