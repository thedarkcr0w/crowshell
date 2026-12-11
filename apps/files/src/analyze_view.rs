//! The Analyze view: WinDirStat-style folder list with size bars, a treemap colored by file
//! type, and a legend of the largest file types.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::Win;

use crate::analyze::{self, Scan, Tree};
use crate::listing::size_text;

const ROW_H: f32 = 26.0;
const LEGEND_H: f32 = 132.0;
const HEAD_H: f32 = 34.0;
/// Children listed per folder (the rest are summarized in one line).
const MAX_CHILDREN: usize = 300;

/// Colors for the largest file types, in rank order; everything else is gray.
const PALETTE: [Color; 12] = [
    Color::rgba(10, 132, 255, 1.0),
    Color::rgba(48, 209, 88, 1.0),
    Color::rgba(255, 159, 10, 1.0),
    Color::rgba(191, 90, 242, 1.0),
    Color::rgba(255, 69, 58, 1.0),
    Color::rgba(100, 210, 255, 1.0),
    Color::rgba(255, 55, 95, 1.0),
    Color::rgba(94, 92, 230, 1.0),
    Color::rgba(255, 214, 10, 1.0),
    Color::rgba(102, 212, 207, 1.0),
    Color::rgba(172, 142, 104, 1.0),
    Color::rgba(142, 142, 147, 1.0),
];
const OTHER: Color = Color::rgba(99, 99, 102, 1.0);
const FOLDER: Color = Color::rgba(72, 72, 78, 1.0);

/// Cached treemap: zoom node, size in whole DIPs, and the leaf rectangles.
type Leaves = (u32, (i32, i32), Vec<(u32, Rect)>);

/// The treemap as it was drawn, for a zoom node and a size in pixels: it has thousands of tiles,
/// and the window is drawn again for each move of the pointer.
type Picture = (u32, (u32, u32), Image);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Row(usize),
    Cell(u32),
    ZoomOut,
}

struct Styles {
    row: TextStyle,
    row_r: TextStyle,
    head: TextStyle,
    glyph: TextStyle,
    small: TextStyle,
    big: TextStyle,
}

pub struct Analysis {
    scan: Option<Scan>,
    pub tree: Option<Tree>,
    root: PathBuf,
    zoom: u32,
    selected: Option<u32>,
    expanded: HashSet<u32>,
    pub hover: Option<Hit>,
    scroll: f32,
    /// Treemap leaves for (zoom, size in whole DIPs).
    cache: RefCell<Option<Leaves>>,
    /// The treemap as it was drawn.
    picture: RefCell<Option<Picture>>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    crate::utf16(s)
}

impl Analysis {
    /// Starts scanning `root`; `msg` is posted to `win` with progress and when done.
    pub fn start(root: PathBuf, win: Win, msg: u32, r: &Renderer) -> crow_render::Result<Self> {
        let scan = analyze::start(root.clone(), win, msg);
        Self::new(root, Some(scan), None, r)
    }

    /// A view of an already finished scan (snapshots).
    pub fn finished(tree: Tree, r: &Renderer) -> crow_render::Result<Self> {
        Self::new(tree.root.clone(), None, Some(tree), r)
    }

    fn new(
        root: PathBuf,
        scan: Option<Scan>,
        tree: Option<Tree>,
        r: &Renderer,
    ) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            row: r.text_style(FONT, 12.0, N, Align::Leading)?,
            row_r: r.text_style(FONT, 11.5, N, Align::Trailing)?,
            head: r.text_style(FONT, 12.5, S, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 9.0, N, Align::Center)?,
            small: r.text_style(FONT, 11.0, N, Align::Leading)?,
            big: r.text_style(FONT, 15.0, S, Align::Center)?,
        };
        Ok(Self {
            scan,
            tree,
            root,
            zoom: 0,
            selected: None,
            expanded: HashSet::from([0]),
            hover: None,
            scroll: 0.0,
            cache: RefCell::new(None),
            picture: RefCell::new(None),
            st,
        })
    }

    /// Picks up the finished tree after a scan notification.
    pub fn poll(&mut self) {
        if self.tree.is_none()
            && let Some(t) = self.scan.as_ref().and_then(|s| s.take())
        {
            self.tree = Some(t);
            self.scan = None;
        }
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// The path under a hit (list row or treemap tile), and whether it is a folder.
    pub fn path_at(&self, hit: Hit) -> Option<(PathBuf, bool)> {
        let t = self.tree.as_ref()?;
        let id = self.node_at(hit)?;
        Some((t.path_of(id), t.nodes[id as usize].is_dir))
    }

    fn node_at(&self, hit: Hit) -> Option<u32> {
        match hit {
            Hit::Cell(id) => Some(id),
            Hit::Row(i) => self.rows().get(i).map(|(id, _)| *id),
            Hit::ZoomOut => None,
        }
    }

    /// Selects the first file under `node` that is shown in the list (snapshots).
    pub fn select_largest_file(&mut self) {
        let Some(t) = &self.tree else { return };
        let mut id = 0u32;
        while t.nodes[id as usize].is_dir {
            let Some(&c) = t.children(id).first() else {
                return;
            };
            self.expanded.insert(id);
            id = c;
        }
        self.selected = Some(id);
    }

    fn color_of(&self, tree: &Tree, node: u32) -> Color {
        let n = &tree.nodes[node as usize];
        if n.is_dir {
            return FOLDER;
        }
        tree.top_exts
            .iter()
            .take(PALETTE.len())
            .position(|(e, _)| *e == n.ext)
            .map_or(OTHER, |i| PALETTE[i])
    }

    /// Visible list rows: (node, depth); children of expanded folders, largest first.
    fn rows(&self) -> Vec<(u32, u8)> {
        let Some(t) = &self.tree else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut stack = vec![(0u32, 0u8)];
        while let Some((id, depth)) = stack.pop() {
            out.push((id, depth));
            if self.expanded.contains(&id) {
                let kids = t.children(id);
                for &c in kids.iter().take(MAX_CHILDREN).rev() {
                    stack.push((c, depth.saturating_add(1)));
                }
            }
        }
        out
    }

    fn split(&self, area: Rect) -> (Rect, Rect, Rect) {
        let lw = (area.w * 0.46).floor();
        let list = Rect::new(area.x, area.y, lw, area.h - LEGEND_H - 10.0);
        let legend = Rect::new(area.x, area.bottom() - LEGEND_H, lw, LEGEND_H);
        let map = Rect::new(area.x + lw + 12.0, area.y, area.w - lw - 12.0, area.h);
        (list, legend, map)
    }

    fn map_rect(map: Rect) -> Rect {
        Rect::new(map.x, map.y + HEAD_H, map.w, map.h - HEAD_H)
    }

    fn leaves(&self, tree: &Tree, r: Rect) -> std::cell::Ref<'_, Vec<(u32, Rect)>> {
        let key = (self.zoom, (r.w as i32, r.h as i32));
        let stale = self
            .cache
            .borrow()
            .as_ref()
            .is_none_or(|(z, s, _)| (*z, *s) != key);
        if stale {
            let mut out = Vec::new();
            analyze::layout(tree, self.zoom, r, 3.0, &mut out);
            *self.cache.borrow_mut() = Some((self.zoom, key.1, out));
        }
        std::cell::Ref::map(self.cache.borrow(), |c| {
            &c.as_ref().expect("filled above").2
        })
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        let tree = self.tree.as_ref()?;
        let (list, _, map) = self.split(area);
        if list.contains(x, y) {
            let i = ((y - list.y - ROW_H + self.scroll) / ROW_H) as isize;
            let rows = self.rows();
            return (y >= list.y + ROW_H && i >= 0 && (i as usize) < rows.len())
                .then_some(Hit::Row(i as usize));
        }
        if self.zoom != 0 && Rect::new(map.x, map.y, 90.0, HEAD_H - 6.0).contains(x, y) {
            return Some(Hit::ZoomOut);
        }
        let m = Self::map_rect(map);
        if m.contains(x, y) {
            let local = (x - m.x, y - m.y);
            return self
                .leaves(tree, Rect::new(0.0, 0.0, m.w, m.h))
                .iter()
                .find(|(_, r)| r.contains(local.0, local.1))
                .map(|(id, _)| Hit::Cell(*id));
        }
        None
    }

    /// Select (and expand the folder) on click; a click on a treemap cell selects it and opens
    /// its folders in the list.
    pub fn click(&mut self, hit: Hit) {
        let Some(tree) = &self.tree else { return };
        match hit {
            Hit::Row(i) => {
                if let Some((id, _)) = self.rows().get(i).copied() {
                    self.selected = Some(id);
                    if tree.nodes[id as usize].is_dir && !self.expanded.insert(id) && id != 0 {
                        self.expanded.remove(&id);
                    }
                }
            }
            Hit::Cell(id) => {
                self.selected = Some(id);
                let mut p = tree.nodes[id as usize].parent;
                loop {
                    self.expanded.insert(p);
                    if p == 0 {
                        break;
                    }
                    p = tree.nodes[p as usize].parent;
                }
            }
            Hit::ZoomOut => {
                self.zoom = tree.nodes[self.zoom as usize].parent;
            }
        }
    }

    /// Double-click: zoom the treemap into a folder.
    pub fn double_click(&mut self, hit: Hit) {
        let Some(tree) = &self.tree else { return };
        let id = match hit {
            Hit::Row(i) => self.rows().get(i).map(|(id, _)| *id),
            // A tile: zoom one level, into the folder below the current one that holds it.
            Hit::Cell(mut id) => {
                while id != 0 && tree.nodes[id as usize].parent != self.zoom {
                    id = tree.nodes[id as usize].parent;
                }
                (id != 0).then_some(id)
            }
            Hit::ZoomOut => None,
        };
        if let Some(id) = id
            && tree.nodes[id as usize].is_dir
        {
            self.zoom = id;
        }
    }

    pub fn wheel(&mut self, delta: f32, area: Rect) {
        let (list, _, _) = self.split(area);
        let max = (self.rows().len() as f32 * ROW_H - (list.h - ROW_H)).max(0.0);
        self.scroll = (self.scroll - crow_win32::wheel::by(delta, ROW_H * 3.0, list.h - ROW_H))
            .clamp(0.0, max);
    }

    pub fn status(&self) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        if let Some(s) = &self.scan {
            let p = &s.progress;
            return format!(
                "Analyzing {} …  {} folders · {} files · {} · {:.1} s",
                self.root.display(),
                p.dirs.load(Relaxed),
                p.files.load(Relaxed),
                size_text(p.bytes.load(Relaxed)),
                s.started.elapsed().as_secs_f32()
            );
        }
        let Some(t) = &self.tree else {
            return "The scan stopped.".into();
        };
        if let Some(id) = self.hover.and_then(|h| self.node_at(h)) {
            let n = &t.nodes[id as usize];
            let share = n.size as f64 / t.nodes[0].size.max(1) as f64 * 100.0;
            return format!(
                "{}  ·  {}  ·  {:.1}% of the folder",
                t.path_of(id).display(),
                size_text(n.size),
                share
            );
        }
        let mut s = format!(
            "{} in {} and {} · scanned in {:.2} s · double-click a folder to zoom",
            size_text(t.nodes[0].size),
            crow_ui::counted(t.nodes[0].files as usize, "file"),
            crow_ui::counted(t.dirs as usize, "folder"),
            t.elapsed.as_secs_f32()
        );
        if t.denied > 0 {
            s.push_str(&format!(
                " · {} folders could not be read (access denied)",
                t.denied
            ));
        }
        s
    }

    /// The treemap's tiles, from the top left.
    fn draw_tiles(&self, c: &mut Canvas<'_>, tree: &Tree, m: Rect) {
        let leaves = self.leaves(tree, Rect::new(0.0, 0.0, m.w, m.h));
        for (id, r) in leaves.iter() {
            if r.w < 0.5 || r.h < 0.5 {
                continue;
            }
            let color = self.color_of(tree, *id);
            c.fill_rect(*r, color.with_alpha(0.85));
            if r.w > 3.0 && r.h > 3.0 {
                // A lighter top-left edge gives each tile a little depth (cushion-like).
                c.fill_rect(
                    Rect::new(r.x, r.y, r.w, 1.0),
                    Color::rgba(255, 255, 255, 0.18),
                );
                c.fill_rect(
                    Rect::new(r.x, r.y, 1.0, r.h),
                    Color::rgba(255, 255, 255, 0.10),
                );
                c.fill_rect(
                    Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0),
                    Color::rgba(0, 0, 0, 0.35),
                );
            }
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect) {
        let (list, legend, map) = self.split(area);
        let Some(tree) = &self.tree else {
            // Scanning: live counters in a card.
            c.fill_round_rect(area, 14.0, CARD);
            let mid = area.y + area.h / 2.0;
            let head = if self.scan.is_some() {
                "Analyzing…"
            } else {
                "The scan stopped."
            };
            c.text(
                &utf16(head),
                &self.st.big,
                Rect::new(area.x, mid - 34.0, area.w, 26.0),
                TEXT,
            );
            if let Some(s) = &self.scan {
                use std::sync::atomic::Ordering::Relaxed;
                let p = &s.progress;
                let line = format!(
                    "{} folders  ·  {} files  ·  {}",
                    p.dirs.load(Relaxed),
                    p.files.load(Relaxed),
                    size_text(p.bytes.load(Relaxed))
                );
                c.text(
                    &utf16(&line),
                    &self.st.big,
                    Rect::new(area.x, mid, area.w, 24.0),
                    MUTED,
                );
            }
            return;
        };

        // Folder list.
        c.fill_round_rect(list, 12.0, CARD);
        c.text(
            &utf16("Name"),
            &self.st.head,
            Rect::new(list.x + 12.0, list.y, 200.0, ROW_H),
            MUTED,
        );
        c.text(
            &utf16("Size      Files"),
            &self.st.row_r,
            Rect::new(list.x, list.y, list.w - 12.0, ROW_H),
            MUTED,
        );
        let body = Rect::new(list.x, list.y + ROW_H, list.w, list.h - ROW_H);
        let rows = self.rows();
        c.clip(body, |c| {
            let first = (self.scroll / ROW_H) as usize;
            for (k, (id, depth)) in rows
                .iter()
                .enumerate()
                .skip(first)
                .take((body.h / ROW_H) as usize + 2)
            {
                let y = body.y + k as f32 * ROW_H - self.scroll;
                let r = Rect::new(body.x + 4.0, y, body.w - 8.0, ROW_H);
                let n = &tree.nodes[*id as usize];
                if self.selected == Some(*id) {
                    c.fill_round_rect(r, 6.0, SELECTED);
                } else if self.hover == Some(Hit::Row(k)) {
                    c.fill_round_rect(r, 6.0, CARD_HOVER);
                }
                let x = r.x + 6.0 + *depth as f32 * 14.0;
                if n.is_dir {
                    let g = if self.expanded.contains(id) {
                        "\u{E70D}"
                    } else {
                        "\u{E76C}"
                    };
                    c.text(
                        &utf16(g),
                        &self.st.glyph,
                        Rect::new(x, y, 12.0, ROW_H),
                        MUTED,
                    );
                } else {
                    c.fill_round_rect(
                        Rect::new(x + 2.0, y + 9.0, 8.0, 8.0),
                        2.0,
                        self.color_of(tree, *id),
                    );
                }
                let name = if *id == 0 {
                    self.root.display().to_string()
                } else {
                    tree.name(*id).to_string()
                };
                let bar_x = r.right() - 178.0;
                c.text(
                    &utf16(&name),
                    &self.st.row,
                    Rect::new(x + 16.0, y, (bar_x - x - 24.0).max(0.0), ROW_H),
                    TEXT,
                );
                // Share of the parent folder.
                let parent_size = if *id == 0 {
                    n.size
                } else {
                    tree.nodes[n.parent as usize].size
                };
                let f = n.size as f32 / parent_size.max(1) as f32;
                let bar = Rect::new(bar_x, y + 10.0, 44.0, 6.0);
                c.fill_round_rect(bar, 3.0, BORDER);
                c.fill_round_rect(Rect::new(bar.x, bar.y, bar.w * f, bar.h), 3.0, ACCENT);
                c.text(
                    &utf16(&size_text(n.size)),
                    &self.st.row_r,
                    Rect::new(bar.right(), y, 82.0, ROW_H),
                    TEXT,
                );
                c.text(
                    &utf16(&n.files.to_string()),
                    &self.st.row_r,
                    Rect::new(bar.right() + 82.0, y, 50.0, ROW_H),
                    MUTED,
                );
            }
        });

        // Legend: largest file types.
        c.fill_round_rect(legend, 12.0, CARD);
        c.text(
            &utf16("Largest file types"),
            &self.st.head,
            Rect::new(legend.x + 12.0, legend.y + 4.0, 200.0, 24.0),
            MUTED,
        );
        let total = tree.nodes[0].size.max(1);
        for (i, (e, s)) in tree.top_exts.iter().take(8).enumerate() {
            let col = i % 2;
            let row = i / 2;
            let x = legend.x + 12.0 + col as f32 * (legend.w - 24.0) / 2.0;
            let y = legend.y + 30.0 + row as f32 * 24.0;
            c.fill_round_rect(Rect::new(x, y + 7.0, 10.0, 10.0), 3.0, PALETTE[i]);
            let ext = &tree.exts[*e as usize];
            let label = format!(
                "{}  {}  {:.0}%",
                if ext.is_empty() {
                    "(none)".to_string()
                } else {
                    format!(".{ext}")
                },
                size_text(*s),
                *s as f32 / total as f32 * 100.0
            );
            c.text(
                &utf16(&label),
                &self.st.small,
                Rect::new(x + 16.0, y, (legend.w - 24.0) / 2.0 - 20.0, 24.0),
                TEXT,
            );
        }

        // Treemap header and map.
        let zoom_name = if self.zoom == 0 {
            self.root.display().to_string()
        } else {
            tree.path_of(self.zoom).display().to_string()
        };
        if self.zoom != 0 {
            let up = Rect::new(map.x, map.y, 84.0, HEAD_H - 6.0);
            c.fill_round_rect(
                up,
                8.0,
                if self.hover == Some(Hit::ZoomOut) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(
                &utf16("\u{E74A}  Up"),
                &self.st.row,
                up.inset(12.0, 0.0),
                TEXT,
            );
        }
        let hx = if self.zoom != 0 {
            map.x + 94.0
        } else {
            map.x + 4.0
        };
        c.text(
            &utf16(&format!(
                "{zoom_name}  ·  {}",
                size_text(tree.nodes[self.zoom as usize].size)
            )),
            &self.st.head,
            Rect::new(hx, map.y, map.right() - hx, HEAD_H - 6.0),
            TEXT,
        );
        let m = Self::map_rect(map);
        c.fill_round_rect(m, 8.0, Color::rgba(0, 0, 0, 0.25));
        let dpi = c.dpi();
        let k = dpi / 96.0;
        let px = |v: f32| (v * k).round().max(1.0);
        let size = (px(m.w) as u32, px(m.h) as u32);
        let mut picture = self.picture.borrow_mut();
        if picture
            .as_ref()
            .is_none_or(|p| (p.0, p.1) != (self.zoom, size))
        {
            *picture = r
                .pixels(size.0, size.1, dpi as u32, |c| self.draw_tiles(c, tree, m))
                .and_then(|p| r.image_from_pixels(&p, 96.0))
                .ok()
                .map(|i| (self.zoom, size, i));
        }
        match &*picture {
            Some((_, _, i)) => {
                // From pixel to pixel.
                let (x, y) = (px(m.x) / k, px(m.y) / k);
                let at = Rect::new(x, y, size.0 as f32 / k, size.1 as f32 / k);
                c.image(i, at, 1.0);
                c.set_origin(m.x, m.y);
            }
            None => {
                c.set_origin(m.x, m.y);
                self.draw_tiles(c, tree, m);
            }
        }
        let leaves = self.leaves(tree, Rect::new(0.0, 0.0, m.w, m.h));
        let sel = self.selected;
        if let Some(s) = sel
            && let Some((_, r)) = leaves.iter().find(|(id, _)| *id == s)
        {
            c.stroke_round_rect(r.inset(-1.0, -1.0), 2.0, TEXT, 2.0);
        }
        drop(leaves);
        c.set_origin(0.0, 0.0);
    }
}
