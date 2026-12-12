//! The classic start menu (`start.classic`; the launcher stays the default): two columns, as
//! Windows 7's. On the left the programs pinned to it and those used most, "All programs" as
//! the tree of the Start menu's folders, and a search box; on the right the user, their
//! folders, this PC and its settings, and the power button.
//!
//! Its own window and handler, as the launcher: the dock posts [`TOGGLE`] and creates it when
//! it is first wanted. What is read from the disk (the tree, icons) is read by a worker.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::opening;
use crow_render::{
    Align, Canvas, Color, Frame, Image, LayeredSurface, Pixels, Rect, Renderer, TextStyle,
};
use crow_ui::menu;
use crow_win32::files::{self, Known};
use crow_win32::msg::*;
use crow_win32::shell::{self, Bgra};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, dpi, monitor, session,
};

use crate::glass::Glass;
use crate::launcher;
use crate::pins::Pin;
use crate::place::Spot;
use crate::programs::{self, Node, Usage};
use crate::search;
use crate::theme::*;

/// As [`launcher::TOGGLE`].
pub const TOGGLE: u32 = WM_APP + 180;
const READY: u32 = WM_APP + 181;
const FRAME: u32 = WM_APP + 182;
/// To the dock: open the launcher with what was typed, whose characters follow
/// ([`Classic::typed`]); open the Run window.
pub const SEARCH_FILES: u32 = WM_APP + 183;
pub const RUN: u32 = WM_APP + 184;

const MENU_CLASS: &str = "CrowShell.StartMenu";

// Geometry, DIPs.
const W: f32 = 476.0;
const H: f32 = 592.0;
const PAD: f32 = 10.0;
const LEFT_W: f32 = 290.0;
const RADIUS: f32 = 18.0;
const M: f32 = 26.0;
const SEARCH_H: f32 = 38.0;
const ALL_H: f32 = 34.0;
const ROW: f32 = 40.0;
const TREE_ROW: f32 = 30.0;
const ICON: f32 = 26.0;
const TREE_ICON: f32 = 18.0;
const SEP: f32 = 11.0;
const PICTURE: f32 = 58.0;
const PLACE_H: f32 = 34.0;
const POWER_H: f32 = 34.0;
/// Icons are read at this size, in pixels at 100 %.
const ICON_PX: f32 = 32.0;

/// A thing that can be started.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Target {
    /// A shortcut, program or file.
    Path(PathBuf),
    /// An app by its id.
    App(String),
    /// What the launcher calls `crowshell:...`.
    Ours(&'static str),
}

/// One line of the left column.
#[derive(Clone, Debug)]
enum Row {
    Program {
        name: String,
        target: Target,
        glyph: Option<char>,
        depth: usize,
        pinned: bool,
    },
    Folder {
        name: String,
        /// Its place in the tree, the names from the top on.
        key: String,
        depth: usize,
        open: bool,
    },
    Header(&'static str),
    Sep,
    /// Runs what was typed; looks for files called so.
    Run,
    Files,
}

impl Row {
    fn can_pick(&self) -> bool {
        !matches!(self, Row::Header(_) | Row::Sep)
    }
}

/// The right column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    User,
    Folder(Known, &'static str),
    Companion(&'static str, &'static str),
    Run,
    Sep,
}

const PLACES: [Place; 14] = [
    Place::Folder(Known::Documents, "Documents"),
    Place::Folder(Known::Pictures, "Pictures"),
    Place::Folder(Known::Music, "Music"),
    Place::Folder(Known::Downloads, "Downloads"),
    Place::Companion("crowshell-games.exe", "Games"),
    Place::Sep,
    Place::Companion("crowshell-files.exe", "This PC"),
    Place::Companion("crowshell-settings.exe", "Control Panel"),
    Place::Companion("crowshell-settings.exe printers", "Devices and printers"),
    Place::Companion("crowshell-manage.exe", "Manage"),
    Place::Companion("crowshell-settings.exe default-apps", "Default programs"),
    Place::Companion("crowshell-gadgets.exe --gallery", "Gadgets"),
    Place::Sep,
    Place::Run,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Row(usize),
    All,
    Place(usize),
    User,
    Power,
    PowerMore,
}

enum Ask {
    /// The Start menu's folders, and with it Store apps at this icon size.
    Programs(Option<u32>),
    Icon(Target, u32),
}

enum Found {
    Tree(Vec<Node>),
    Apps(Vec<shell::AppEntry>),
    Icon(Target, Option<Bgra>),
}

struct Styles {
    item: TextStyle,
    item_small: TextStyle,
    bold: TextStyle,
    header: TextStyle,
    place: TextStyle,
    user: TextStyle,
    avatar: TextStyle,
    glyph: TextStyle,
    small_glyph: TextStyle,
    search: TextStyle,
    button: TextStyle,
}

/// What is shown, apart from the window; for `--snapshot-classic` too.
pub struct Model {
    renderer: Renderer,
    st: Styles,
    tree: Vec<Node>,
    apps: Vec<(String, String)>,
    pins: Vec<Pin>,
    used: Vec<(String, PathBuf)>,
    icons: HashMap<Target, Option<Image>>,
    /// Icons asked for and not here yet.
    asked: RefCell<HashSet<Target>>,
    all: bool,
    open: HashSet<String>,
    query: String,
    rows: Vec<Row>,
    selected: Option<usize>,
    hover: Option<Hit>,
    scroll: f32,
    user: Vec<u16>,
    picture: Option<Image>,
    /// "Shut down" was clicked once.
    armed: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// A program's name by its file: its description, or the file's name.
fn name_of(path: &Path) -> String {
    let p = path.to_string_lossy();
    crow_win32::process::file_description(&p)
        .filter(|d| !d.trim().is_empty())
        .or_else(|| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// The account's picture, where Windows keeps copies of it for other programs to show.
fn picture_file() -> Option<PathBuf> {
    let sid = crow_win32::account::user_sid()?;
    let public = std::env::var_os("PUBLIC")?;
    let dir = Path::new(&public).join("AccountPictures").join(sid);
    let mut found: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            name.ends_with(".jpg") || name.ends_with(".png")
        })
        .filter_map(|e| Some((e.metadata().ok()?.len(), e.path())))
        .filter(|(len, _)| *len < 2 * 1024 * 1024)
        .collect();
    found.sort();
    // Neither the smallest nor the largest.
    let i = found.len() / 2;
    found.into_iter().nth(i).map(|f| f.1)
}

impl Model {
    fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            item: r.text_style(FONT, 13.0, N, Align::Leading)?,
            item_small: r.text_style(FONT, 12.5, N, Align::Leading)?,
            bold: r.text_style(FONT, 12.5, S, Align::Leading)?,
            header: r.text_style(FONT, 11.5, S, Align::Leading)?,
            place: r.text_style(FONT, 13.0, N, Align::Leading)?,
            user: r.text_style(FONT, 13.5, S, Align::Leading)?,
            avatar: r.text_style(FONT_DISPLAY, 24.0, S, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 15.0, N, Align::Center)?,
            small_glyph: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            search: r.text_style(FONT, 13.0, N, Align::Leading)?,
            button: r.text_style(FONT, 12.5, S, Align::Center)?,
        };
        let px = dpi::to_px(PICTURE, dpi::system_dpi()).max(48) as u32 * 2;
        let picture = picture_file()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| r.decode_bytes(&b, px).ok())
            .and_then(|p| r.image_from_pixels(&p, 96.0).ok());
        Ok(Self {
            st,
            renderer: r,
            tree: Vec::new(),
            apps: Vec::new(),
            pins: Vec::new(),
            used: Vec::new(),
            icons: HashMap::new(),
            asked: Default::default(),
            all: false,
            open: HashSet::new(),
            query: String::new(),
            rows: Vec::new(),
            selected: None,
            hover: None,
            scroll: 0.0,
            user: utf16(&session::display_name()),
            picture,
            armed: false,
        })
    }

    // --- Where things are (DIPs, from the panel's top left) ---

    fn left() -> Rect {
        Rect::new(PAD, PAD, LEFT_W, H - 2.0 * PAD)
    }

    /// The list, above "All programs" and the search box.
    fn list() -> Rect {
        let l = Self::left();
        Rect::new(l.x, l.y + 6.0, l.w, l.h - SEARCH_H - ALL_H - 22.0)
    }

    fn all_row() -> Rect {
        let l = Self::list();
        Rect::new(l.x + 6.0, l.bottom() + 4.0, l.w - 12.0, ALL_H)
    }

    fn search_box() -> Rect {
        let l = Self::left();
        Rect::new(l.x + 8.0, l.bottom() - SEARCH_H - 8.0, l.w - 16.0, SEARCH_H)
    }

    fn right() -> Rect {
        let x = PAD + LEFT_W + PAD;
        Rect::new(x, PAD, W - x - PAD, H - 2.0 * PAD)
    }

    fn user_rect() -> Rect {
        let r = Self::right();
        Rect::new(r.x, r.y + 2.0, r.w, PICTURE + 38.0)
    }

    fn places() -> Vec<(Place, Rect)> {
        let r = Self::right();
        let mut y = Self::user_rect().bottom() + 6.0;
        PLACES
            .iter()
            .map(|p| {
                let h = if *p == Place::Sep { SEP } else { PLACE_H };
                let at = Rect::new(r.x, y, r.w, h);
                y += h;
                (*p, at)
            })
            .collect()
    }

    /// The power button, and the arrow beside it.
    fn power() -> (Rect, Rect) {
        let r = Self::right();
        let y = r.bottom() - POWER_H - 6.0;
        let main = Rect::new(r.x + 2.0, y, r.w - 40.0, POWER_H);
        (
            main,
            Rect::new(main.right() + 2.0, y, r.w - 40.0 - main.w + 34.0, POWER_H),
        )
    }

    fn row_h(&self, row: &Row) -> f32 {
        match row {
            Row::Sep => SEP,
            Row::Header(_) => 26.0,
            _ if self.all && self.query.is_empty() => TREE_ROW,
            _ => ROW,
        }
    }

    fn rows_h(&self) -> f32 {
        self.rows.iter().map(|r| self.row_h(r)).sum()
    }

    fn max_scroll(&self) -> f32 {
        (self.rows_h() - Self::list().h).max(0.0)
    }

    fn row_rects(&self) -> Vec<Rect> {
        let l = Self::list();
        let mut y = l.y - self.scroll;
        self.rows
            .iter()
            .map(|r| {
                let h = self.row_h(r);
                let at = Rect::new(l.x + 6.0, y, l.w - 12.0, h);
                y += h;
                at
            })
            .collect()
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if Self::list().contains(x, y) {
            let i = self.row_rects().iter().position(|r| r.contains(x, y))?;
            return self.rows[i].can_pick().then_some(Hit::Row(i));
        }
        if Self::all_row().contains(x, y) {
            return Some(Hit::All);
        }
        let (power, more) = Self::power();
        if power.contains(x, y) {
            return Some(Hit::Power);
        }
        if more.contains(x, y) {
            return Some(Hit::PowerMore);
        }
        if Self::user_rect().contains(x, y) {
            return Some(Hit::User);
        }
        Self::places()
            .iter()
            .position(|(p, r)| *p != Place::Sep && r.contains(x, y))
            .map(Hit::Place)
    }

    // --- What is listed ---

    fn refresh(&mut self) {
        // What is on a network share or a stick is not looked at: of a share that is gone
        // Windows says nothing for 20 s, and the dock would wait that long. Started, it says.
        let near = |p: &Path| files::is_on_fixed_drive(&p.to_string_lossy());
        self.pins = programs::pins();
        self.pins.retain(|p| {
            let p = Path::new(&p.path);
            !near(p) || p.exists()
        });
        let pinned: Vec<String> = self.pins.iter().map(Pin::key).collect();
        self.used = Usage::load()
            .top(24)
            .into_iter()
            .filter(|p| !pinned.contains(&p.to_lowercase()))
            .map(PathBuf::from)
            .filter(|p| !near(p) || p.is_file())
            .filter(|p| !launcher::hides_windows() || !programs::windows_own(p))
            .map(|p| (name_of(&p), p))
            .collect();
    }

    fn program(name: &str, path: &Path, pinned: bool) -> Row {
        Row::Program {
            name: name.into(),
            target: Target::Path(path.to_path_buf()),
            glyph: None,
            depth: 0,
            pinned,
        }
    }

    /// What is listed now, for what is typed and open.
    fn build(&mut self) {
        let mut rows = Vec::new();
        if !self.query.trim().is_empty() {
            self.build_found(&mut rows);
        } else if self.all {
            self.build_tree(&mut rows);
        } else {
            let room = (Self::list().h / ROW) as usize;
            let pins = self.pins.len().min(room);
            for p in self.pins.iter().take(pins) {
                rows.push(Self::program(&p.name, Path::new(&p.path), true));
            }
            let more = room.saturating_sub(pins + 1);
            if pins > 0 && !self.used.is_empty() && more > 0 {
                rows.push(Row::Sep);
            }
            for (name, path) in self.used.iter().take(more) {
                rows.push(Self::program(name, path, false));
            }
        }
        self.rows = rows;
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
        self.selected = match self.query.trim().is_empty() {
            true => None,
            false => self.rows.iter().position(Row::can_pick),
        };
    }

    fn build_found(&self, rows: &mut Vec<Row>) {
        let q = self.query.trim();
        let mut programs: Vec<(u32, String, Target)> = programs::flat(&self.tree)
            .into_iter()
            .map(|(n, p)| (n, Target::Path(p)))
            .chain(
                self.apps
                    .iter()
                    .map(|(n, id)| (n.clone(), Target::App(id.clone()))),
            )
            .filter(|(n, _)| !n.to_lowercase().starts_with("uninstall"))
            .filter_map(|(n, t)| Some((search::score(&n, q)?, n, t)))
            .collect();
        programs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut pages: Vec<(u32, &str, char, &'static str)> = launcher::PAGES
            .iter()
            .filter_map(|(name, words, glyph, target)| {
                let all = format!("{} {words}", name.to_lowercase());
                Some((search::score(&all, q)?, *name, *glyph, *target))
            })
            .collect();
        pages.sort_by_key(|p| std::cmp::Reverse(p.0));
        if !programs.is_empty() {
            rows.push(Row::Header("Programs"));
        }
        for (_, name, target) in programs.into_iter().take(7) {
            rows.push(Row::Program {
                name,
                target,
                glyph: None,
                depth: 0,
                pinned: false,
            });
        }
        if !pages.is_empty() {
            rows.push(Row::Header("Control Panel"));
        }
        for (_, name, glyph, target) in pages.into_iter().take(4) {
            rows.push(Row::Program {
                name: name.into(),
                target: Target::Ours(target),
                glyph: Some(glyph),
                depth: 0,
                pinned: false,
            });
        }
        if rows.is_empty() {
            rows.push(Row::Run);
        } else {
            rows.push(Row::Sep);
        }
        rows.push(Row::Files);
    }

    fn build_tree(&self, rows: &mut Vec<Row>) {
        fn walk(
            rows: &mut Vec<Row>,
            open: &HashSet<String>,
            nodes: &[Node],
            at: &str,
            depth: usize,
        ) {
            for n in nodes {
                match &n.path {
                    Some(p) => rows.push(Row::Program {
                        name: n.name.clone(),
                        target: Target::Path(p.clone()),
                        glyph: None,
                        depth,
                        pinned: false,
                    }),
                    None => {
                        let key = format!("{at}\\{}", n.name);
                        let is_open = open.contains(&key);
                        rows.push(Row::Folder {
                            name: n.name.clone(),
                            key: key.clone(),
                            depth,
                            open: is_open,
                        });
                        if is_open {
                            walk(rows, open, &n.children, &key, depth + 1);
                        }
                    }
                }
            }
        }
        // Store apps are in no folder: among the programs at the top, by name.
        let mut top: Vec<Row> = Vec::new();
        walk(&mut top, &self.open, &self.tree, "", 0);
        let first_folder = top
            .iter()
            .position(|r| matches!(r, Row::Folder { .. }))
            .unwrap_or(top.len());
        let rest = top.split_off(first_folder);
        top.extend(self.apps.iter().map(|(name, id)| Row::Program {
            name: name.clone(),
            target: Target::App(id.clone()),
            glyph: None,
            depth: 0,
            pinned: false,
        }));
        let name = |r: &Row| match r {
            Row::Program { name, .. } => name.to_lowercase(),
            _ => String::new(),
        };
        top.sort_by_key(name);
        rows.extend(top);
        rows.extend(rest);
    }

    /// The icons that show now and are not here: asked for once.
    fn wanted(&self) -> Vec<Target> {
        let l = Self::list();
        let mut asked = self.asked.borrow_mut();
        self.rows
            .iter()
            .zip(self.row_rects())
            .filter(|(_, r)| r.bottom() > l.y - 200.0 && r.y < l.bottom() + 200.0)
            .filter_map(|(r, _)| match r {
                Row::Program {
                    target,
                    glyph: None,
                    ..
                } => Some(target.clone()),
                _ => None,
            })
            .filter(|t| !self.icons.contains_key(t) && asked.insert(t.clone()))
            .collect()
    }

    fn take_icon(&mut self, t: Target, b: Option<Bgra>) {
        let img = b.and_then(|b| {
            let pixels = Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            };
            self.renderer.image_from_pixels(&pixels, 96.0).ok()
        });
        self.asked.borrow_mut().remove(&t);
        self.icons.insert(t, img);
    }

    fn step(&mut self, by: isize) {
        let live: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.rows[i].can_pick())
            .collect();
        if live.is_empty() {
            return;
        }
        let n = live.len() as isize;
        let now = self
            .selected
            .and_then(|s| live.iter().position(|&i| i == s));
        let next = match now {
            Some(p) => (p as isize + by).rem_euclid(n),
            None if by > 0 => 0,
            None => n - 1,
        };
        let i = live[next as usize];
        self.selected = Some(i);
        let l = Self::list();
        let r = self.row_rects()[i];
        if r.y < l.y {
            self.scroll -= l.y - r.y;
        } else if r.bottom() > l.bottom() {
            self.scroll += r.bottom() - l.bottom();
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    // --- Drawing ---

    fn draw(&self, c: &mut Canvas<'_>, o: (f32, f32), glass: Option<&Image>) {
        let panel = Rect::new(o.0, o.1, W, H);
        let glass = glass.filter(|_| c.glass().is_none());
        let dark = Color::rgba(0, 0, 0, 0.45);
        match glass {
            Some(_) => c.shadow_around(panel, RADIUS, 8.0, 24.0, dark),
            None => c.shadow(panel, RADIUS, 8.0, 24.0, dark),
        }
        match glass {
            Some(img) => {
                c.fill_round_rect_image(img, panel, RADIUS);
                c.fill_round_rect(panel, RADIUS, Color::rgba(28, 28, 32, 0.74));
            }
            None => c.panel(panel, RADIUS, SURFACE_SOLID),
        }
        c.fill_round_rect_vgradient(
            Rect::new(panel.x + 1.0, panel.y + 1.0, panel.w - 2.0, 90.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(panel.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        let at = |r: Rect| r.offset(o.0, o.1);

        // The left column is a pane of its own, a little darker.
        let left = at(Self::left());
        c.fill_round_rect(left, RADIUS - 5.0, Color::rgba(0, 0, 0, 0.26));
        c.stroke_round_rect(
            left.inset(0.5, 0.5),
            RADIUS - 5.5,
            BORDER.with_alpha(0.07),
            1.0,
        );
        c.clip(at(Self::list()), |c| self.draw_rows(c, o));
        self.draw_bottom(c, o);
        self.draw_right(c, o);
        // The scroll bar, when there is more than shows.
        let l = at(Self::list());
        let all = self.rows_h();
        if all > l.h + 1.0 {
            let h = (l.h * l.h / all).max(24.0);
            let y = l.y + (l.h - h) * (self.scroll / self.max_scroll().max(1.0));
            c.fill_round_rect(
                Rect::new(l.right() - 5.0, y, 3.0, h),
                1.5,
                Color::rgba(255, 255, 255, 0.25),
            );
        }
    }

    fn draw_rows(&self, c: &mut Canvas<'_>, o: (f32, f32)) {
        let l = Self::list();
        if self.rows.is_empty() {
            let text = if self.all {
                "Reading the programs…"
            } else {
                "Programs you use show here"
            };
            let at = Rect::new(l.x + 16.0, l.y + 10.0, l.w - 32.0, 24.0);
            c.text(
                &utf16(text),
                &self.st.item_small,
                at.offset(o.0, o.1),
                FAINT,
            );
            return;
        }
        let small = self.all && self.query.is_empty();
        for (i, (row, r)) in self.rows.iter().zip(self.row_rects()).enumerate() {
            if r.bottom() < l.y || r.y > l.bottom() {
                continue;
            }
            let r = r.offset(o.0, o.1);
            let hover = self.hover == Some(Hit::Row(i));
            if hover || self.selected == Some(i) {
                c.fill_round_rect(r, 8.0, if hover { CARD_HOVER } else { CARD });
            }
            let icon = if small { TREE_ICON } else { ICON };
            let place = |depth: usize| {
                let x = r.x + 8.0 + depth as f32 * 18.0;
                let ir = Rect::new(x, r.y + (r.h - icon) / 2.0, icon, icon);
                let text = Rect::new(
                    ir.right() + 10.0,
                    r.y,
                    (r.right() - ir.right() - 18.0).max(0.0),
                    r.h,
                );
                (ir, text)
            };
            let style = if small {
                &self.st.item_small
            } else {
                &self.st.item
            };
            match row {
                Row::Sep => c.fill_rect(
                    Rect::new(r.x + 8.0, r.y + r.h / 2.0, r.w - 16.0, 1.0),
                    BORDER.with_alpha(0.10),
                ),
                Row::Header(t) => {
                    let at = Rect::new(r.x + 8.0, r.y, r.w - 16.0, r.h);
                    c.text(&utf16(t), &self.st.header, at, MUTED);
                }
                Row::Program {
                    name,
                    target,
                    glyph,
                    depth,
                    ..
                } => {
                    let (ir, text) = place(*depth);
                    match (self.icons.get(target), glyph) {
                        (Some(Some(img)), _) => c.photo(img, ir, 1.0, false),
                        (_, Some(g)) => c.text(&[*g as u16], &self.st.glyph, ir, ACCENT),
                        _ => c.fill_round_rect(ir.inset(1.0, 1.0), 6.0, CARD),
                    }
                    c.text(&utf16(name), style, text, TEXT);
                }
                Row::Folder {
                    name, depth, open, ..
                } => {
                    let (ir, text) = place(*depth);
                    let g = if *open { '\u{E838}' } else { '\u{E8B7}' };
                    c.text(&[g as u16], &self.st.glyph, ir, AMBER);
                    c.text(&utf16(name), style, text, TEXT);
                }
                Row::Run => {
                    let (ir, text) = place(0);
                    c.text(&[0xE768], &self.st.glyph, ir, ACCENT);
                    let t = format!("Run \u{201C}{}\u{201D}", self.query.trim());
                    c.text(&utf16(&t), style, text, TEXT);
                }
                Row::Files => {
                    let (ir, text) = place(0);
                    c.text(&[0xE721], &self.st.glyph, ir, MUTED);
                    c.text(&utf16("Look for files, too"), style, text, MUTED);
                }
            }
        }
    }

    fn draw_bottom(&self, c: &mut Canvas<'_>, o: (f32, f32)) {
        let at = |r: Rect| r.offset(o.0, o.1);
        let a = at(Self::all_row());
        c.fill_rect(
            Rect::new(a.x + 8.0, a.y - 3.0, a.w - 16.0, 1.0),
            BORDER.with_alpha(0.10),
        );
        if self.hover == Some(Hit::All) {
            c.fill_round_rect(a, 8.0, CARD_HOVER);
        }
        let (glyph, label) = match self.all || !self.query.is_empty() {
            true => (0xE76B, "Back"),
            false => (0xE76C, "All programs"),
        };
        let gr = Rect::new(a.x + 8.0, a.y, 26.0, a.h);
        c.text(&[glyph], &self.st.small_glyph, gr, MUTED);
        let tr = Rect::new(gr.right() + 10.0, a.y, a.w - 60.0, a.h);
        c.text(&utf16(label), &self.st.bold, tr, TEXT);

        let s = at(Self::search_box());
        c.fill_round_rect(s, 10.0, CARD);
        c.stroke_round_rect(s.inset(0.5, 0.5), 9.5, BORDER.with_alpha(0.10), 1.0);
        let t = Rect::new(s.x + 12.0, s.y, s.w - 44.0, s.h);
        let gr = Rect::new(s.right() - 34.0, s.y, 26.0, s.h);
        c.text(&[0xE721], &self.st.glyph, gr, MUTED);
        let mut caret = t.x;
        if self.query.is_empty() {
            let hint = Rect::new(t.x + 4.0, t.y, t.w, t.h);
            c.text(
                &utf16("Search programs and settings"),
                &self.st.search,
                hint,
                FAINT,
            );
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.st.search, t, TEXT);
            caret += self.renderer.measure(&q, &self.st.search).min(t.w) + 1.0;
        }
        c.fill_rect(Rect::new(caret, s.y + 11.0, 1.5, s.h - 22.0), ACCENT);
    }

    fn draw_right(&self, c: &mut Canvas<'_>, o: (f32, f32)) {
        let at = |r: Rect| r.offset(o.0, o.1);
        let u = at(Self::user_rect());
        if self.hover == Some(Hit::User) {
            c.fill_round_rect(u, 12.0, CARD_HOVER);
        }
        let p = Rect::new(u.x + (u.w - PICTURE) / 2.0, u.y + 6.0, PICTURE, PICTURE);
        match &self.picture {
            Some(img) => c.fill_round_rect_image_cover(img, p, 14.0),
            None => {
                c.fill_round_rects_linear(
                    &[p],
                    14.0,
                    (p.x, p.y),
                    (p.right(), p.bottom()),
                    START_LOGO_LIGHT,
                    START_LOGO_DARK,
                );
                let first = String::from_utf16_lossy(&self.user)
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>())
                    .unwrap_or_default();
                c.text(&utf16(&first), &self.st.avatar, p, TEXT);
            }
        }
        c.stroke_round_rect(
            p.inset(0.5, 0.5),
            13.5,
            Color::rgba(255, 255, 255, 0.28),
            1.0,
        );
        let w = self
            .renderer
            .measure(&self.user, &self.st.user)
            .min(u.w - 8.0);
        let name = Rect::new(u.x + (u.w - w) / 2.0 - 1.0, p.bottom() + 5.0, w + 4.0, 22.0);
        c.text(&self.user, &self.st.user, name, TEXT);

        for (i, (place, r)) in Self::places().into_iter().enumerate() {
            let r = at(r);
            if place == Place::Sep {
                c.fill_rect(
                    Rect::new(r.x + 8.0, r.y + r.h / 2.0, r.w - 16.0, 1.0),
                    BORDER.with_alpha(0.10),
                );
                continue;
            }
            if self.hover == Some(Hit::Place(i)) {
                c.fill_round_rect(r, 8.0, CARD_HOVER);
            }
            let label = match place {
                Place::Folder(_, n) | Place::Companion(_, n) => n,
                Place::Run => "Run…",
                Place::User | Place::Sep => "",
            };
            let t = Rect::new(r.x + 14.0, r.y, r.w - 20.0, r.h);
            c.text(&utf16(label), &self.st.place, t, TEXT);
        }

        let (power, more) = Self::power();
        for (r, hit) in [(power, Hit::Power), (more, Hit::PowerMore)] {
            let r = at(r);
            let bg = match (self.hover == Some(hit), hit) {
                (_, Hit::Power) if self.armed => RED.with_alpha(0.85),
                (true, _) => CARD_HOVER,
                _ => CARD,
            };
            c.fill_round_rect(r, 9.0, bg);
            c.stroke_round_rect(r.inset(0.5, 0.5), 8.5, BORDER.with_alpha(0.08), 1.0);
            if hit == Hit::Power {
                let label = if self.armed {
                    "Click again"
                } else {
                    "Shut down"
                };
                c.text(&utf16(label), &self.st.button, r, TEXT);
            } else {
                c.text(&[0xE76C], &self.st.small_glyph, r, TEXT);
            }
        }
    }
}

/// While its menu is open: whether the user went elsewhere from there.
const T_MENU: usize = 1;
const MENU_MS: u32 = 250;

const MI_PIN: usize = 1;
const MI_PIN_DOCK: usize = 2;
const MI_ADMIN: usize = 3;
const MI_WHERE: usize = 4;
const MI_FORGET: usize = 5;
const MI_POWER: usize = 10;
/// Only where Windows can.
const HIBERNATE: &str = "Hibernate";
/// Glyph, label, and what it does, of the arrow beside "Shut down".
type Act = fn() -> crow_win32::Result<()>;
const POWER: [(char, &str, Act); 6] = [
    ('\u{E72E}', "Lock", session::lock),
    ('\u{F3B1}', "Sign out", session::sign_out),
    ('\u{E708}', "Sleep", session::sleep),
    ('\u{E823}', HIBERNATE, session::hibernate),
    ('\u{E777}', "Restart", session::restart),
    ('\u{E7E8}', "Shut down", session::shut_down),
];

pub struct Classic {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    model: Model,
    dock: Win,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    rect: Option<PxRect>,
    glass: Option<Image>,
    visible: bool,
    frame_pending: bool,
    tracking: bool,
    worker: Option<(Sender<Ask>, Receiver<Found>)>,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    menu_open: bool,
    /// The program the open menu is about.
    menu_for: Option<(PathBuf, String)>,
}

/// What one ask finds. On the worker.
fn look(ask: Ask, tx: &Sender<Found>, win: Win) {
    let send = |f: Found| {
        if tx.send(f).is_ok() {
            win.post(READY, 0, 0);
        }
    };
    match ask {
        Ask::Programs(apps) => {
            let mut tree = programs::tree();
            if launcher::hides_windows() {
                tree = programs::without_windows(tree);
            }
            send(Found::Tree(tree));
            if let Some(px) = apps {
                let mut store = Vec::new();
                let r = crate::app_list::installed(px, |a| {
                    // Programs are in the folders; what is not are Store apps.
                    let hidden = launcher::hides_windows()
                        && crow_win32::instead::stands_for_app(&a.parsing);
                    if a.parsing.contains('!') && !hidden {
                        store.push(a);
                    }
                });
                if let Err(e) = r {
                    eprintln!("start menu: Store apps unavailable: {e}");
                }
                send(Found::Apps(store));
            }
        }
        Ask::Icon(t, px) => {
            let icon = match &t {
                Target::Path(p) => files::icon(&p.to_string_lossy(), px),
                Target::App(_) | Target::Ours(_) => None,
            };
            send(Found::Icon(t, icon));
        }
    }
}

impl Classic {
    /// `dock` is told what it does for the menu.
    pub fn new(dock: Win) -> crow_render::Result<Self> {
        Ok(Self {
            halves: Halves::default(),
            model: Model::new()?,
            dock,
            surface: None,
            appear: Default::default(),
            rect: None,
            glass: None,
            visible: false,
            frame_pending: false,
            tracking: false,
            worker: None,
            menu: None,
            menu_open: false,
            menu_for: None,
        })
    }

    fn icon_px(win: Win) -> u32 {
        dpi::to_px(ICON_PX, win.dpi()).max(16) as u32
    }

    fn ask(&mut self, win: Win, a: Ask) {
        if self.worker.is_none() {
            let (tx, asks) = channel::<Ask>();
            let (found, rx) = channel::<Found>();
            let started = std::thread::Builder::new()
                .name("start-menu".into())
                .spawn(move || {
                    let _com = crow_win32::com::init_sta();
                    for a in asks {
                        look(a, &found, win);
                    }
                });
            match started {
                Ok(_) => self.worker = Some((tx, rx)),
                Err(e) => eprintln!("start menu: {e}"),
            }
        }
        if let Some((tx, _)) = &self.worker {
            let _ = tx.send(a);
        }
    }

    fn ask_icons(&mut self, win: Win) {
        let px = Self::icon_px(win);
        for t in self.model.wanted() {
            self.ask(win, Ask::Icon(t, px));
        }
    }

    /// Takes what the worker found.
    fn take(&mut self, win: Win) {
        let found: Vec<Found> = match &self.worker {
            Some((_, rx)) => rx.try_iter().collect(),
            None => return,
        };
        let mut rebuild = false;
        for f in found {
            match f {
                Found::Tree(t) => {
                    rebuild |= t != self.model.tree;
                    self.model.tree = t;
                }
                Found::Apps(apps) => {
                    self.model.apps.clear();
                    for a in apps {
                        let t = Target::App(a.parsing.clone());
                        self.model.take_icon(t, a.icon);
                        self.model.apps.push((a.name, a.parsing));
                    }
                    rebuild = true;
                }
                Found::Icon(t, b) => self.model.take_icon(t, b),
            }
        }
        if rebuild {
            let kept = self.model.selected;
            self.model.build();
            self.model.selected = kept.filter(|&i| i < self.model.rows.len());
            self.ask_icons(win);
        }
        self.request_frame(win);
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    /// The wallpaper behind it, blurred, while it is shown without Aero-glass.
    fn take_glass(&mut self, rect: PxRect, d: u32) {
        self.glass = None;
        if crow_render::glass::get().is_some() {
            return;
        }
        let middle = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let mon = monitor::containing(middle.0, middle.1).or_else(monitor::primary);
        let renderer = &self.model.renderer;
        self.glass = mon.and_then(|mon| {
            let sigma = 30.0 * d as f32 / dpi::BASE_DPI as f32;
            let whose = Some("-start");
            let g = Glass::build(renderer, whose, mon, rect, sigma, GLASS_SATURATION)?;
            g.image(renderer, rect, d)
        });
    }

    fn show(&mut self, win: Win, spot: Spot) {
        let d = spot.fit(win, W, H);
        let w = dpi::to_px(W + 2.0 * M, d);
        let h = dpi::to_px(H + 2.0 * M, d);
        let rect = spot.window(w, h, dpi::to_px(M, d));
        self.take_glass(rect, d);
        self.rect = Some(rect);
        let m = &mut self.model;
        m.all = false;
        m.query.clear();
        m.hover = None;
        m.armed = false;
        m.scroll = 0.0;
        m.refresh();
        m.build();
        // The folders may have changed since; the Store apps are read once.
        let apps = self.model.apps.is_empty().then(|| Self::icon_px(win));
        self.ask(win, Ask::Programs(apps));
        self.ask_icons(win);
        self.visible = true;
        self.appear.begin(win, spot.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("start menu activation refused (foreground lock)");
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        win.kill_timer(T_MENU);
        self.menu_open = false;
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.glass = None;
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let model = &self.model;
        let glass = self.glass.as_ref();
        let r = surface.draw(&model.renderer, rect, win.dpi(), |c| {
            model.draw(c, (M, M), glass);
        });
        self.surface = Some(surface);
        match r {
            // The glass went with the device.
            Ok(Frame::DeviceLost) => {
                self.take_glass(rect, win.dpi());
                self.request_frame(win);
            }
            Ok(_) => {}
            Err(e) => eprintln!("start menu draw failed: {e}"),
        }
    }

    fn changed(&mut self, win: Win) {
        self.model.scroll = 0.0;
        self.model.build();
        self.ask_icons(win);
        self.request_frame(win);
    }

    fn pick(&mut self, win: Win, i: usize) {
        match self.model.rows.get(i).cloned() {
            Some(Row::Program { target, .. }) => {
                self.hide(win);
                let r = match &target {
                    Target::Path(p) => {
                        self.count(p);
                        opening::open(&p.to_string_lossy())
                    }
                    Target::App(id) => opening::open_app(id),
                    Target::Ours(t) => {
                        let exe = t.strip_prefix("crowshell:").unwrap_or(t);
                        crate::open_companion_args(exe, "")
                    }
                };
                if let Err(e) = r {
                    let what = match &target {
                        Target::Path(p) => p.to_string_lossy().into_owned(),
                        Target::App(id) => id.clone(),
                        Target::Ours(t) => t.to_string(),
                    };
                    crate::failed(&what, &e);
                }
            }
            Some(Row::Folder { key, open, .. }) => {
                if open {
                    self.model.open.remove(&key);
                } else {
                    self.model.open.insert(key);
                }
                let scroll = self.model.scroll;
                self.model.build();
                self.model.scroll = scroll.min(self.model.max_scroll());
                self.model.selected = Some(i);
                self.ask_icons(win);
                self.request_frame(win);
            }
            Some(Row::Run) => {
                let q = self.model.query.trim().to_string();
                self.hide(win);
                if let Err(e) = crate::run_box::run_later(&q) {
                    eprintln!("could not run {q}: {e}");
                }
            }
            Some(Row::Files) => {
                // The launcher looks for files; it gets what was typed, as if typed there.
                let q = self.model.query.clone();
                self.hide(win);
                self.dock.post(SEARCH_FILES, 0, 0);
                for c in q.encode_utf16() {
                    self.dock.post(SEARCH_FILES, c as usize, 1);
                }
            }
            Some(Row::Header(_) | Row::Sep) | None => {}
        }
    }

    /// Counts a start from here for the list of programs used most: the program itself, not
    /// the shortcut to it.
    fn count(&self, path: &Path) {
        let is = |p: &Path, x: &str| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(x));
        let target = if is(path, "lnk") {
            files::link_target(path)
        } else {
            Some(path.to_path_buf())
        };
        if let Some(t) = target.filter(|t| is(t, "exe")) {
            Usage::count(&t.to_string_lossy());
        }
    }

    fn go(&mut self, win: Win, p: Place) {
        self.hide(win);
        let r = match p {
            Place::Folder(k, _) => files::known_folder(k).map_or(Ok(()), |f| opening::open(&f)),
            Place::Companion(exe, _) => crate::open_companion_args(exe, ""),
            Place::User => crate::open_companion_args("crowshell-settings.exe account", ""),
            Place::Run => {
                self.dock.post(RUN, 0, 0);
                Ok(())
            }
            Place::Sep => Ok(()),
        };
        if let Err(e) = r {
            eprintln!("start menu: {e}");
        }
    }

    fn click(&mut self, win: Win, hit: Hit) {
        match hit {
            Hit::Row(i) => self.pick(win, i),
            Hit::All => {
                if self.model.query.is_empty() {
                    self.model.all = !self.model.all;
                } else {
                    self.model.query.clear();
                    self.model.all = false;
                }
                self.changed(win);
            }
            Hit::Place(i) => self.go(win, PLACES[i]),
            Hit::User => self.go(win, Place::User),
            Hit::Power if !self.model.armed => {
                self.model.armed = true;
                self.request_frame(win);
            }
            Hit::Power => {
                self.hide(win);
                if let Err(e) = session::shut_down() {
                    eprintln!("shut down: {e}");
                }
            }
            Hit::PowerMore => {
                let hibernates = crow_win32::power::can().hibernate;
                let entries = POWER
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| hibernates || p.1 != HIBERNATE)
                    .map(|(i, (glyph, label, _))| menu::Entry::Item {
                        id: MI_POWER + i,
                        glyph: *glyph,
                        label: (*label).into(),
                        danger: false,
                    })
                    .collect();
                self.open_menu(win, entries);
            }
        }
    }

    /// The menu of a program, with the right button.
    fn context(&mut self, win: Win, i: usize) {
        let Some(Row::Program {
            name,
            target: Target::Path(path),
            pinned,
            ..
        }) = self.model.rows.get(i).cloned()
        else {
            return;
        };
        let item = |id, glyph, label: &str| menu::Entry::Item {
            id,
            glyph,
            label: label.into(),
            danger: false,
        };
        let is_exe = path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("exe"));
        let mut v = vec![
            menu::Entry::Header(name.clone()),
            item(MI_ADMIN, '\u{E7EF}', "Run as administrator"),
            item(MI_WHERE, '\u{E838}', "Open its folder"),
            menu::Entry::Separator,
        ];
        v.push(if pinned {
            item(MI_PIN, '\u{E77A}', "Unpin from Start")
        } else {
            item(MI_PIN, '\u{E718}', "Pin to Start")
        });
        v.push(item(MI_PIN_DOCK, '\u{E718}', "Pin to the dock"));
        if !pinned && is_exe && !self.model.all && self.model.query.is_empty() {
            v.push(item(MI_FORGET, '\u{E711}', "Don't list it here"));
        }
        self.menu_for = Some((path, name));
        self.open_menu(win, v);
    }

    fn open_menu(&mut self, win: Win, entries: Vec<menu::Entry>) {
        if self.menu.is_none() {
            let made = crate::create_panel(MENU_CLASS, "CrowShell start menu", menu::Menu::new);
            match made {
                Ok(m) => self.menu = Some(m),
                Err(e) => eprintln!("start menu's menus unavailable: {e}"),
            }
        }
        let (Some((w, _, mailbox)), Some(at)) = (&self.menu, monitor::cursor()) else {
            return;
        };
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at,
            placement: menu::Placement::AtCursor,
            reply_to: win,
        });
        self.menu_open = true;
        w.win().post(menu::SHOW, 0, 0);
        win.set_timer(T_MENU, MENU_MS);
    }

    /// Its menu is gone: so is this, unless the user is back here.
    fn watch_menu(&mut self, win: Win) {
        let open = self
            .menu
            .as_ref()
            .is_some_and(|(w, _, _)| w.win().hwnd().is_visible());
        if !open {
            win.kill_timer(T_MENU);
            self.menu_open = false;
            if crow_win32::hwnd::foreground() != Some(win.hwnd()) {
                self.hide(win);
            }
        }
    }

    fn menu_picked(&mut self, win: Win, id: usize) {
        self.menu_open = false;
        if let Some((_, label, f)) = id.checked_sub(MI_POWER).and_then(|i| POWER.get(i)) {
            self.hide(win);
            if let Err(e) = f() {
                eprintln!("{label}: {e}");
            }
            return;
        }
        let Some((path, name)) = self.menu_for.take() else {
            return;
        };
        let text = path.to_string_lossy().into_owned();
        let pin = || Pin {
            path: text.clone(),
            name: name.clone(),
        };
        match id {
            MI_PIN => {
                let mut pins = programs::pins();
                let before = pins.len();
                pins.retain(|p| p.key() != pin().key());
                if pins.len() == before {
                    pins.push(pin());
                }
                programs::save_pins(&pins);
                self.model.refresh();
                self.changed(win);
            }
            MI_PIN_DOCK => {
                // The dock pins what is dropped on it; this is the same.
                crate::pins::add(pin());
                self.dock.post(crate::PINS_CHANGED, 0, 0);
                self.hide(win);
            }
            MI_ADMIN => {
                self.hide(win);
                if let Err(e) = opening::run_as(&text, "") {
                    crate::failed(&text, &e);
                }
            }
            MI_WHERE => {
                self.hide(win);
                let real = files::link_target(&path).unwrap_or(path);
                let args = format!("--select \"{}\"", real.display());
                if let Err(e) =
                    crate::open_companion_args(&format!("crowshell-files.exe {args}"), "")
                {
                    eprintln!("could not show {}: {e}", real.display());
                }
            }
            MI_FORGET => {
                Usage::forget(&text);
                self.model.refresh();
                self.changed(win);
            }
            _ => {}
        }
        if self.visible {
            win.show_and_activate();
        }
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d) - M, dpi::to_dips(y, d) - M)
    }

    fn typed(&mut self, win: Win, ch: u32) {
        let q = &mut self.model.query;
        match ch {
            0x08 => {
                q.pop();
            }
            0x7F => q.clear(), // Ctrl+Backspace
            0x16 => {
                let t = crow_win32::clipboard::get_text(win).unwrap_or_default();
                q.extend(t.chars().filter(|c| !c.is_control()));
            }
            c if c >= 0x20 => q.extend(char::from_u32(c)),
            _ => return,
        }
        self.model.all = false;
        self.changed(win);
    }
}

impl WindowHandler for Classic {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => self.hide(win),
            TOGGLE => {
                if self.visible {
                    self.hide(win);
                } else {
                    self.show(win, launcher::spot_of(m.wparam, m.lparam));
                }
            }
            READY => self.take(win),
            FRAME => self.render(win),
            menu::PICKED => self.menu_picked(win, m.wparam),
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
            }
            WM_TIMER if m.wparam == T_MENU => self.watch_menu(win),
            WM_PAINT => win.paint(|| ()),
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    // Its own menu may be open over it.
                    let to_menu = Hwnd::from_param(m.lparam as usize).is_some_and(|h| {
                        self.menu
                            .as_ref()
                            .is_some_and(|(w, _, _)| w.win().hwnd() == h)
                    });
                    if !(self.menu_open && to_menu) {
                        self.hide(win);
                    }
                } else {
                    self.menu_open = false;
                }
                return None;
            }
            WM_CHAR => self.typed(win, m.wparam as u32),
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_ESCAPE.0 {
                    if !self.model.query.is_empty() || self.model.all {
                        self.model.query.clear();
                        self.model.all = false;
                        self.changed(win);
                    } else {
                        self.hide(win);
                    }
                } else if k == VK_DOWN.0 || k == VK_UP.0 {
                    self.model.step(if k == VK_DOWN.0 { 1 } else { -1 });
                    self.ask_icons(win);
                    self.request_frame(win);
                } else if k == VK_RIGHT.0 || k == VK_LEFT.0 {
                    // Opens and closes a folder of the tree.
                    let i = self.model.selected;
                    if let Some(i) = i
                        && let Some(Row::Folder { open, .. }) = self.model.rows.get(i)
                        && *open != (k == VK_RIGHT.0)
                    {
                        self.pick(win, i);
                    }
                } else if k == VK_RETURN.0 {
                    if let Some(i) = self.model.selected {
                        self.pick(win, i);
                    }
                } else {
                    return None;
                }
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let (x, y) = self.point(win, &m);
                let hover = self.model.hit(x, y);
                if hover != self.model.hover {
                    self.model.hover = hover;
                    self.model.armed = false;
                    self.request_frame(win);
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.model.hover.take().is_some() {
                    self.request_frame(win);
                }
            }
            WM_MOUSEWHEEL => {
                let notches = m.wheel_delta() as f32 / 120.0;
                let by = crow_win32::wheel::by(notches, 60.0, Model::list().h);
                let next = (self.model.scroll - by).clamp(0.0, self.model.max_scroll());
                if next != self.model.scroll {
                    self.model.scroll = next;
                    self.model.hover = None;
                    self.ask_icons(win);
                    self.request_frame(win);
                }
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                if let Some(h) = self.model.hit(x, y) {
                    self.click(win, h);
                }
            }
            WM_RBUTTONUP => {
                let (x, y) = self.point(win, &m);
                if let Some(Hit::Row(i)) = self.model.hit(x, y) {
                    self.context(win, i);
                }
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Renders the menu over the wallpaper: as it opens, or with "all" its programs, or with
/// something typed.
pub fn snapshot(path: &str, query: &str) -> crow_win32::Result<()> {
    let mon = monitor::primary().ok_or_else(crow_win32::Error::empty)?;
    let d = crate::snapshot_dpi();
    let mut m = Model::new()?;
    m.tree = programs::tree();
    m.refresh();
    if m.used.is_empty() {
        // The machine has no history of it: some programs every one has.
        for p in [
            "C:\\Windows\\notepad.exe",
            "C:\\Windows\\System32\\mspaint.exe",
        ] {
            if Path::new(p).is_file() {
                m.used.push((name_of(Path::new(p)), p.into()));
            }
        }
    }
    if query == "all" {
        m.all = true;
        if let Some(n) = m.tree.iter().find(|n| n.is_folder()) {
            m.open.insert(format!("\\{}", n.name));
        }
    } else {
        m.query = query.into();
    }
    m.build();
    m.hover = Some(Hit::Place(0));
    let px = dpi::to_px(ICON_PX, d).max(16) as u32;
    for t in m.wanted() {
        if let Target::Path(p) = &t {
            let icon = files::icon(&p.to_string_lossy(), px);
            m.take_icon(t.clone(), icon);
        }
    }
    let w = dpi::to_px(W + 2.0 * M, d);
    let h = dpi::to_px(H + 2.0 * M, d);
    let rect = PxRect {
        left: 200,
        top: mon.monitor.bottom - h - 64,
        right: 200 + w,
        bottom: mon.monitor.bottom - 64,
    };
    let glass = |sigma: f32| {
        let g = Glass::build(&m.renderer, None, mon, rect, sigma, GLASS_SATURATION)?;
        g.image(&m.renderer, rect, d)
    };
    let (plain, blurred) = (glass(0.0), glass(30.0));
    m.renderer.snapshot(w as u32, h as u32, d, path, |c| {
        let (cw, ch) = c.size();
        if let Some(img) = &plain {
            c.image(img, Rect::new(0.0, 0.0, cw, ch), 1.0);
        }
        m.draw(c, (M, M), blurred.as_ref());
    })?;
    println!("start menu snapshot {path}: {} rows", m.rows.len());
    Ok(())
}
