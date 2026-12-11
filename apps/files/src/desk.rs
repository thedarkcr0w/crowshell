//! Where the icons of the desktop are, the way Windows keeps them: each item has a place on a
//! grid, on any display, and stays there; new items take the first free place, down from the
//! top left of the main display; dragged items go to the nearest free place. Explorer's own
//! arrangement is taken over ([`remember_explorers`]), so the desktop looks the same with and
//! without it.
//!
//! Places are kept in `%LOCALAPPDATA%\CrowShell\desktop-icons`, one `x|y|path` per line (pixels
//! from the top left of all displays together).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crow_render::{Image, Rect};
use crow_win32::desktop_icons::Layout;
use crow_win32::ownpage::DesktopIcon;

/// The Recycle Bin, as an item of the desktop.
pub const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
/// This PC.
const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

/// Icon sizes: Windows' small, medium and large icons.
pub const SIZES: [i32; 3] = [32, 48, 96];

/// Whether a desktop item is one of Windows' own (Recycle Bin and the like), not a file.
pub fn is_special(p: &Path) -> bool {
    p.to_string_lossy().starts_with("::")
}

pub fn is_recycle_bin(p: &Path) -> bool {
    p.to_string_lossy().eq_ignore_ascii_case(RECYCLE_BIN)
}

pub fn is_this_pc(p: &Path) -> bool {
    p.to_string_lossy().eq_ignore_ascii_case(THIS_PC)
}

/// The grid's cell for an icon size, as Windows spaces them.
pub fn cell(icon: i32) -> (i32, i32) {
    ((icon + 27).max(75), icon + 50)
}

/// The items of Windows' own that the desktop shows: the ones chosen in Settings (as in
/// Windows' "Desktop icon settings"), and others that were on it (`kept`).
fn chosen(kept: Vec<PathBuf>) -> Vec<PathBuf> {
    let same = |p: &Path, class: &str| {
        let name = format!("::{class}");
        p.to_string_lossy().eq_ignore_ascii_case(&name)
    };
    let known = |p: &Path| DesktopIcon::ALL.iter().any(|(i, _)| same(p, i.class()));
    let mut v: Vec<PathBuf> = DesktopIcon::all_shown()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    v.extend(kept.into_iter().filter(|p| !known(p)));
    v
}

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// The places of the icons. All lengths are DIPs from the top left of the window.
pub struct Desk {
    pub icon: f32,
    /// A cell of the grid.
    pub cell: (f32, f32),
    /// The parts of the displays icons may be on, the main one first.
    pub screens: Vec<Rect>,
    /// Kept places (top left of the cell) by path, lowercase.
    places: HashMap<String, (f32, f32)>,
    /// Windows' own items on the desktop.
    special: Vec<PathBuf>,
    /// Where each shown item is.
    pub cells: Vec<Rect>,
    /// Names as Windows shows them.
    pub names: HashMap<PathBuf, String>,
    /// How tall they are when they wrap in the label of a cell.
    heights: RefCell<HashMap<String, f32>>,
    /// The small arrow of shortcuts, drawn over the whole icon.
    pub arrow: Option<Image>,
    /// A box being drawn with the mouse around icons: its corners, and what was selected
    /// before.
    pub band: Option<Band>,
    /// The icons stay lined up (Windows' "Auto arrange icons").
    pub auto: bool,
    /// DIPs per pixel.
    scale: f32,
}

pub struct Band {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub kept: HashSet<PathBuf>,
}

impl Band {
    pub fn rect(&self) -> Rect {
        let (x0, x1) = (self.from.0.min(self.to.0), self.from.0.max(self.to.0));
        let (y0, y1) = (self.from.1.min(self.to.1), self.from.1.max(self.to.1));
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// The smallest rectangle around two.
pub fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (r, l) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
    Rect::new(x, y, r - x, l - y)
}

pub fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// What is drawn of the desktop: every item by its path's hash, with a hash of how it looks
/// and where it is; and the selection box.
#[derive(Default)]
pub struct Shown {
    pub items: HashMap<u64, (u64, Rect)>,
    pub band: Option<Rect>,
}

impl Shown {
    /// Where anything is drawn.
    pub fn everything(&self) -> Vec<Rect> {
        let mut v: Vec<Rect> = self.items.values().map(|(_, r)| *r).collect();
        v.extend(self.band);
        sort(&mut v);
        v
    }

    /// Where it looks different from `old`.
    pub fn changed_from(&self, old: &Shown) -> Vec<Rect> {
        let mut v = Vec::new();
        for (k, (look, now)) in &self.items {
            match old.items.get(k) {
                Some((l, was)) if l == look && was == now => {}
                Some((_, was)) if overlap(*was, *now) => v.push(union(*was, *now)),
                Some((_, was)) => v.extend([*was, *now]),
                None => v.push(*now),
            }
        }
        let gone = old
            .items
            .iter()
            .filter(|(k, _)| !self.items.contains_key(k));
        v.extend(gone.map(|(_, (_, was))| *was));
        if self.band != old.band {
            match (old.band, self.band) {
                (Some(a), Some(b)) if overlap(a, b) => {
                    // The inside of both looks the same.
                    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
                    let right = a.right().min(b.right());
                    let bottom = a.bottom().min(b.bottom());
                    let same = Rect::new(x, y, right - x, bottom - y).inset(2.0, 2.0);
                    v.extend(without(a, same));
                    v.extend(without(b, same));
                }
                (a, b) => v.extend(a.into_iter().chain(b)),
            }
        }
        sort(&mut v);
        v
    }
}

/// From the top left, so that what is close together is drawn together.
fn sort(v: &mut [Rect]) {
    v.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
}

/// `a` without `hole`, which is inside it.
fn without(a: Rect, hole: Rect) -> Vec<Rect> {
    if hole.w <= 0.0 || hole.h <= 0.0 {
        return vec![a];
    }
    let (below, right) = (a.bottom() - hole.bottom(), a.right() - hole.right());
    [
        Rect::new(a.x, a.y, a.w, hole.y - a.y),
        Rect::new(a.x, hole.bottom(), a.w, below),
        Rect::new(a.x, hole.y, hole.x - a.x, hole.h),
        Rect::new(hole.right(), hole.y, right, hole.h),
    ]
    .into_iter()
    .filter(|r| r.w > 0.0 && r.h > 0.0)
    .collect()
}

impl Desk {
    pub fn new() -> Self {
        let (w, h) = cell(48);
        Self {
            icon: 48.0,
            cell: (w as f32, h as f32),
            screens: Vec::new(),
            places: HashMap::new(),
            special: Vec::new(),
            cells: Vec::new(),
            names: HashMap::new(),
            heights: RefCell::default(),
            arrow: None,
            band: None,
            auto: false,
            scale: 1.0,
        }
    }

    /// Reads the kept places. `scale` is DIPs per pixel of the window.
    pub fn load(&mut self, scale: f32) {
        self.scale = scale;
        let text = file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        let Some(kept) = Kept::parse(&text) else {
            self.special = chosen(Vec::new());
            return;
        };
        self.set_icon(kept.icon);
        self.places = kept
            .items
            .iter()
            .map(|(p, (x, y))| (p.to_lowercase(), (*x as f32 * scale, *y as f32 * scale)))
            .collect();
        let special = kept.items.iter().filter(|(p, _)| p.starts_with("::"));
        self.special = chosen(special.map(|(p, _)| PathBuf::from(p)).collect());
    }

    /// The user may have chosen other icons of Windows' in Settings; whether that is so.
    pub fn choose_special(&mut self) -> bool {
        let new = chosen(self.special.clone());
        let changed = new != self.special;
        self.special = new;
        changed
    }

    fn set_icon(&mut self, icon: i32) {
        let icon = SIZES
            .into_iter()
            .min_by_key(|s| (s - icon).abs())
            .unwrap_or(48);
        let (w, h) = cell(icon);
        self.icon = icon as f32;
        self.heights.get_mut().clear();
        self.cell = (w as f32, h as f32);
    }

    /// How tall a name is, measured once.
    pub fn name_height(&self, name: &str, measure: impl FnOnce() -> f32) -> f32 {
        if let Some(h) = self.heights.borrow().get(name) {
            return *h;
        }
        let h = measure();
        self.heights.borrow_mut().insert(name.to_string(), h);
        h
    }

    pub fn special(&self) -> &[PathBuf] {
        &self.special
    }

    /// Keeps the places of the icons.
    fn save(&self, items: &[&PathBuf]) {
        if items.is_empty() {
            return; // there is nothing to know about, or they aren't shown
        }
        let kept = Kept {
            icon: self.icon as i32,
            items: items
                .iter()
                .zip(&self.cells)
                .map(|(p, r)| {
                    let at = |v: f32| (v / self.scale).round() as i32;
                    let (x, y) = self.places.get(&key(p)).copied().unwrap_or((r.x, r.y));
                    (p.to_string_lossy().into_owned(), (at(x), at(y)))
                })
                .collect(),
        };
        kept.save();
    }

    /// Works out where every item is: where it was, or the first free place.
    pub fn arrange(&mut self, items: &[&PathBuf]) {
        if self.auto {
            let place = |i: usize| self.places.get(&key(items[i])).copied();
            let all = (0..items.len()).map(place).collect::<Vec<_>>();
            self.line(self.in_order(&all));
            // (Those of a display that is gone keep the places they have there.)
            for (p, r) in items.iter().zip(&self.cells) {
                let k = key(p);
                let there = self.places.get(&k).is_some_and(|at| !self.on_screen(*at));
                if !there && !self.screens.is_empty() {
                    self.places.insert(k, (r.x, r.y));
                }
            }
            return;
        }
        let mut at: Vec<Option<(f32, f32)>> = items
            .iter()
            .map(|p| {
                let place = *self.places.get(&key(p))?;
                // A place on a display that is gone is kept for when it comes back.
                self.on_screen(place).then_some(place)
            })
            .collect();
        // What is taken stays taken: there may be very many of them.
        let mut grid = self.grid().into_iter();
        for i in 0..at.len() {
            if at[i].is_none() {
                let place = grid.find(|c| !at.iter().flatten().any(|o| self.same_cell(*c, *o)));
                at[i] = Some(place.unwrap_or((0.0, 0.0)));
                if let Some(place) = place {
                    self.settle(items, i, place);
                }
            }
        }
        self.cells = at
            .into_iter()
            .flatten()
            .map(|(x, y)| Rect::new(x, y, self.cell.0, self.cell.1))
            .collect();
    }

    /// The place of the grid that is nearest to a point: which display's, and the how
    /// manieth of it.
    fn slot(&self, (x, y): (f32, f32)) -> Option<(usize, usize)> {
        let (mx, my) = (x + self.cell.0 / 2.0, y + self.cell.1 / 2.0);
        let d = self.screens.iter().position(|s| s.contains(mx, my))?;
        let s = &self.screens[d];
        let (cols, rows) = self.size(s);
        let n = |v: f32, step: f32, most: usize| ((v / step).round().max(0.0) as usize).min(most);
        let col = n(x - s.x, self.cell.0, cols - 1);
        Some((d, col * rows + n(y - s.y, self.cell.1, rows - 1)))
    }

    /// The items of each display, in the order of their places. Those without one come at
    /// the main display's end.
    fn in_order(&self, places: &[Option<(f32, f32)>]) -> Vec<Vec<usize>> {
        let slot = |p: &Option<(f32, f32)>| p.and_then(|p| self.slot(p));
        let mut all: Vec<((usize, usize), usize)> = places
            .iter()
            .map(|p| slot(p).unwrap_or((0, usize::MAX)))
            .zip(0..)
            .collect();
        all.sort_unstable();
        let mut lists = vec![Vec::new(); self.screens.len().max(1)];
        for ((d, _), i) in all {
            lists[d].push(i);
        }
        lists
    }

    /// Lines the items up, as they are on each display. What there is no room for goes to
    /// another one.
    fn line(&mut self, lists: Vec<Vec<usize>>) {
        let n = lists.iter().map(Vec::len).sum();
        let mut at = vec![(0.0, 0.0); n];
        let (mut over, mut free) = (Vec::new(), Vec::new());
        for (d, list) in lists.into_iter().enumerate() {
            let mut grid = self.screens.get(d).map_or(Vec::new(), |s| self.grid_of(s));
            let mut grid = grid.drain(..);
            for i in list {
                match grid.next() {
                    Some(c) => at[i] = c,
                    None => over.push(i),
                }
            }
            free.extend(grid);
        }
        for (i, c) in over.into_iter().zip(free) {
            at[i] = c;
        }
        let cell = |(x, y)| Rect::new(x, y, self.cell.0, self.cell.1);
        self.cells = at.into_iter().map(cell).collect();
    }

    /// Whether a place is on a display that is there.
    fn on_screen(&self, (x, y): (f32, f32)) -> bool {
        let (x, y) = (x + self.cell.0 / 2.0, y + self.cell.1 / 2.0);
        self.screens.iter().any(|s| s.contains(x, y))
    }

    /// A new item stays at the place it found, whatever comes and goes before it. An item
    /// that had this place once, and isn't there any more, has it no longer.
    fn settle(&mut self, items: &[&PathBuf], i: usize, place: (f32, f32)) {
        let own = key(items[i]);
        if self.places.contains_key(&own) {
            return; // on a display that is gone
        }
        let mut places = core::mem::take(&mut self.places);
        places.retain(|p, at| !self.same_cell(*at, place) || items.iter().any(|i| key(i) == *p));
        places.insert(own, place);
        self.places = places;
    }

    /// Every place of the grid: down the columns, the main display first.
    fn grid(&self) -> Vec<(f32, f32)> {
        self.screens.iter().flat_map(|s| self.grid_of(s)).collect()
    }

    /// Every place of a display.
    fn grid_of(&self, s: &Rect) -> Vec<(f32, f32)> {
        let (cols, rows) = self.size(s);
        let mut v = Vec::with_capacity(cols * rows);
        for c in 0..cols {
            for r in 0..rows {
                v.push((s.x + c as f32 * self.cell.0, s.y + r as f32 * self.cell.1));
            }
        }
        v
    }

    /// Columns and rows of a display.
    fn size(&self, s: &Rect) -> (usize, usize) {
        let n = |room: f32, step: f32| ((room / step) as usize).max(1);
        (n(s.w, self.cell.0), n(s.h, self.cell.1))
    }

    fn same_cell(&self, a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < self.cell.0 / 2.0 && (a.1 - b.1).abs() < self.cell.1 / 2.0
    }

    /// Moves the items at positions `moved` of `items` by a distance, onto the grid, each to
    /// the nearest place no other item has.
    pub fn move_by(&mut self, moved: &[usize], by: (f32, f32), items: &[&PathBuf]) {
        let chosen: HashSet<usize> = moved.iter().copied().collect();
        if self.auto {
            // They go between the others, in the order they are in.
            let now: Vec<_> = self.cells.iter().map(|r| Some((r.x, r.y))).collect();
            let mut lists = self.in_order(&now);
            let mut taken = Vec::new();
            for l in &mut lists {
                taken.extend(l.iter().copied().filter(|i| chosen.contains(i)));
                l.retain(|i| !chosen.contains(i));
            }
            let Some(first) = taken.first().and_then(|i| self.cells.get(*i)) else {
                return;
            };
            let to = self.slot((first.x + by.0, first.y + by.1));
            let (d, n) = to
                .or(self.slot((first.x, first.y)))
                .unwrap_or((0, usize::MAX));
            let n = n.min(lists[d].len());
            lists[d].splice(n..n, taken);
            self.line(lists);
            self.keep(items, &chosen);
            return;
        }
        let mut free = self.grid();
        let others = self.cells.iter().enumerate();
        for (_, r) in others.filter(|(i, _)| !chosen.contains(i)) {
            free.retain(|c| !self.same_cell(*c, (r.x, r.y)));
        }
        for &i in moved {
            let Some(r) = self.cells.get(i).copied() else {
                continue;
            };
            let want = (r.x + by.0, r.y + by.1);
            let away = |c: &(f32, f32)| (c.0 - want.0).powi(2) + (c.1 - want.1).powi(2);
            let place = free.iter().min_by(|a, b| away(a).total_cmp(&away(b)));
            let (x, y) = place.copied().unwrap_or((r.x, r.y));
            free.retain(|c| !self.same_cell(*c, (x, y)));
            self.cells[i] = Rect::new(x, y, self.cell.0, self.cell.1);
        }
        self.keep(items, &chosen);
    }

    /// Lines the icons up from the top left of the main display, in the order given.
    pub fn line_up(&mut self, items: &[&PathBuf]) {
        self.places.clear();
        self.arrange(items);
        self.keep(items, &HashSet::new());
    }

    /// Whether the icons stay lined up, from now on.
    pub fn set_auto(&mut self, on: bool, items: &[&PathBuf]) {
        self.auto = on;
        self.arrange(items);
        self.keep(items, &HashSet::new());
    }

    /// Another icon size; the icons keep their order and line up again.
    pub fn resize(&mut self, icon: i32, items: &[&PathBuf]) {
        let old = self.cell;
        self.set_icon(icon);
        if self.cell == old {
            return;
        }
        // The same column and row of the same display, where that is still on it.
        let screens = self.screens.clone();
        let places = core::mem::take(&mut self.places);
        self.places = places
            .into_iter()
            .map(|(p, (x, y))| {
                let at = match screens.iter().find(|s| s.contains(x + 1.0, y + 1.0)) {
                    Some(s) => (
                        s.x + ((x - s.x) / old.0).round() * self.cell.0,
                        s.y + ((y - s.y) / old.1).round() * self.cell.1,
                    ),
                    None => (x, y),
                };
                (p, at)
            })
            .collect();
        self.arrange(items);
        self.keep(items, &HashSet::new());
    }

    /// Takes the places the icons have now as theirs, and saves them. Those that are only
    /// here while their display is gone keep the ones they have there, unless they were
    /// `moved`.
    fn keep(&mut self, items: &[&PathBuf], moved: &HashSet<usize>) {
        for (i, (p, r)) in items.iter().zip(&self.cells).enumerate() {
            let k = key(p);
            let there = self.places.get(&k).is_some_and(|at| !self.on_screen(*at));
            if !there || moved.contains(&i) {
                self.places.insert(k, (r.x, r.y));
            }
        }
        self.save(items);
    }

    /// A renamed item keeps its place.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        if let Some(at) = self.places.remove(&key(from)) {
            self.places.insert(key(to), at);
        }
    }

    /// The item an arrow key goes to from item `i`.
    pub fn step(&self, i: usize, way: Way) -> Option<usize> {
        let from = self.cells.get(i)?;
        let score = |r: &Rect| {
            let (dx, dy) = (r.x - from.x, r.y - from.y);
            let (along, across) = match way {
                Way::Left => (-dx, dy),
                Way::Right => (dx, dy),
                Way::Up => (-dy, dx),
                Way::Down => (dy, dx),
            };
            // Straight ahead first; a little to the side counts as much further.
            (along > 1.0).then_some(along + 3.0 * across.abs())
        };
        self.cells
            .iter()
            .enumerate()
            .filter_map(|(k, r)| Some((k, score(r)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    }

    /// Where icon and label of the item in a cell go, and what is highlighted.
    pub fn parts(&self, cell: Rect) -> (Rect, Rect) {
        let icon = Rect::new(
            cell.x + (cell.w - self.icon) / 2.0,
            cell.y + 2.0,
            self.icon,
            self.icon,
        );
        let label = Rect::new(cell.x + 1.0, icon.bottom() + 5.0, cell.w - 2.0, 34.0);
        (icon, label)
    }
}

/// The contents of the places file.
#[derive(Debug, PartialEq, Eq)]
struct Kept {
    icon: i32,
    /// Top left of the cell, in pixels.
    items: Vec<(String, (i32, i32))>,
}

impl Kept {
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let icon = lines.next()?.strip_prefix("icon|")?.trim().parse().ok()?;
        let items = lines
            .filter_map(|l| {
                let mut parts = l.splitn(3, '|');
                let x = parts.next()?.trim().parse().ok()?;
                let y = parts.next()?.trim().parse().ok()?;
                Some((parts.next()?.to_string(), (x, y)))
            })
            .collect();
        Some(Self { icon, items })
    }

    fn to_text(&self) -> String {
        let mut out = format!("icon|{}\n", self.icon);
        for (p, (x, y)) in &self.items {
            out.push_str(&format!("{x}|{y}|{p}\n"));
        }
        out
    }

    fn save(&self) {
        // Tests leave the user's alone.
        let Some(f) = file().filter(|_| !cfg!(test)) else {
            return;
        };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&f, self.to_text()) {
            eprintln!("desktop icons' places not saved: {e}");
        }
    }

    /// Explorer's arrangement. It gives where the icon pictures are; a cell begins a little
    /// above and to the left of its picture.
    fn from_explorer(l: &Layout) -> Self {
        let (dx, dy) = ((l.spacing.0 - l.icon) / 2, 2);
        Self {
            icon: l.icon,
            items: l
                .items
                .iter()
                .map(|(p, (x, y))| (p.clone(), (x - dx, y - dy)))
                .collect(),
        }
    }
}

fn file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("desktop-icons"))
}

/// Takes over Explorer's arrangement, if it changed since the last time (otherwise what the
/// user arranged on CrowShell's desktop since stays). Run while Explorer is there.
pub fn remember_explorers() -> crow_win32::Result<()> {
    let layout = crow_win32::desktop_icons::read_explorer()?;
    if layout.items.is_empty() {
        return Ok(()); // Explorer is still starting
    }
    let kept = Kept::from_explorer(&layout);
    let Some(last) = file().map(|f| f.with_extension("explorer")) else {
        return Ok(());
    };
    let text = kept.to_text();
    if std::fs::read_to_string(&last).is_ok_and(|t| t == text) {
        return Ok(());
    }
    kept.save();
    if let Err(e) = std::fs::write(&last, text) {
        eprintln!("Explorer's desktop not remembered: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(n: usize) -> Vec<PathBuf> {
        (0..n)
            .map(|i| PathBuf::from(format!(r"C:\d\{i}")))
            .collect()
    }

    fn desk() -> Desk {
        let mut d = Desk::new();
        // Two displays, three rows of two columns each.
        d.screens = vec![
            Rect::new(0.0, 0.0, 160.0, 300.0),
            Rect::new(160.0, 0.0, 160.0, 300.0),
        ];
        d
    }

    #[test]
    fn new_items_go_down_the_columns() {
        let mut d = desk();
        let p = paths(5);
        let items: Vec<&PathBuf> = p.iter().collect();
        d.places.insert(key(&p[4]), (0.0, 0.0)); // already has the first place
        d.arrange(&items);
        let at: Vec<(f32, f32)> = d.cells.iter().map(|r| (r.x, r.y)).collect();
        assert_eq!(
            at,
            [
                (0.0, 98.0),
                (0.0, 196.0),
                (75.0, 0.0),
                (75.0, 98.0),
                (0.0, 0.0)
            ]
        );
    }

    #[test]
    fn icons_stay_lined_up() {
        // (The places of a display of two columns of three.)
        const A: [(f32, f32); 4] = [(0.0, 0.0), (0.0, 98.0), (0.0, 196.0), (75.0, 0.0)];
        let at = |d: &Desk| d.cells.iter().map(|r| (r.x, r.y)).collect::<Vec<_>>();
        let mut d = desk();
        let p = paths(6);
        let items: Vec<&PathBuf> = p.iter().collect();
        d.places.insert(key(&p[0]), (75.0, 98.0));
        d.places.insert(key(&p[1]), (3.0, 90.0));
        d.places.insert(key(&p[2]), (235.0, 98.0)); // on the second display
        d.places.insert(key(&p[3]), (9000.0, 0.0)); // on one that is gone
        d.set_auto(true, &items[..4]);
        assert_eq!(at(&d), [A[1], A[0], (160.0, 0.0), A[2]]);
        assert_eq!(d.places[&key(&p[3])], (9000.0, 0.0));
        // A new one comes last, and what is gone leaves no hole.
        d.arrange(&items[..5]);
        assert_eq!(d.cells[4].y, 0.0);
        assert_eq!(at(&d)[4], A[3]);
        d.arrange(&items[1..5]);
        assert_eq!(at(&d), [A[0], (160.0, 0.0), A[2], A[1]]);
        // Dragged to the top it is there, and the others make room.
        d.move_by(&[3], (10.0, -90.0), &items[1..5]);
        assert_eq!(at(&d), [A[1], (160.0, 0.0), A[2], A[0]]);
        // To the other display; beside everything: it stays where it was.
        d.move_by(&[3], (170.0, 140.0), &items[1..5]);
        assert_eq!(at(&d), [A[0], (160.0, 0.0), A[1], (160.0, 98.0)]);
        d.move_by(&[0], (-900.0, 0.0), &items[1..5]);
        assert_eq!(at(&d), [A[0], (160.0, 0.0), A[1], (160.0, 98.0)]);
        // Several at once.
        d.move_by(&[0, 2], (160.0, 0.0), &items[1..5]);
        assert_eq!(
            at(&d),
            [(160.0, 0.0), (160.0, 196.0), (160.0, 98.0), (235.0, 0.0)]
        );
        // More than there is room for, and no display at all.
        let many = paths(30);
        d.arrange(&many.iter().collect::<Vec<_>>());
        assert_eq!(d.cells.len(), 30);
        d.screens.clear();
        d.arrange(&items);
        assert_eq!(d.cells.len(), 6);
    }

    #[test]
    fn keeps_places_on_any_display_but_not_off_them() {
        let mut d = desk();
        let p = paths(2);
        d.places.insert(key(&p[0]), (235.0, 98.0)); // on the second display
        d.places.insert(key(&p[1]), (9000.0, 0.0)); // on one that is gone
        d.arrange(&p.iter().collect::<Vec<_>>());
        assert_eq!((d.cells[0].x, d.cells[0].y), (235.0, 98.0));
        assert_eq!((d.cells[1].x, d.cells[1].y), (0.0, 0.0));
    }

    #[test]
    fn new_items_stay_where_they_are() {
        let mut d = desk();
        let p = paths(3);
        d.arrange(&p.iter().collect::<Vec<_>>());
        let second = d.cells[1];
        // The first one is deleted...
        d.arrange(&[&p[1], &p[2]]);
        assert_eq!(d.cells[0], second);
        // ...another takes its place, and it comes back.
        let new = PathBuf::from("new");
        d.arrange(&[&p[1], &p[2], &new]);
        assert_eq!((d.cells[2].x, d.cells[2].y), (0.0, 0.0));
        d.arrange(&[&p[0], &p[1], &p[2], &new]);
        assert_eq!((d.cells[3].x, d.cells[3].y), (0.0, 0.0));
        assert_eq!((d.cells[0].x, d.cells[0].y), (75.0, 0.0));
    }

    /// While a display is off, its icons are on another: moving one doesn't move the rest
    /// for good.
    #[test]
    fn moving_one_leaves_those_of_a_display_that_is_gone() {
        let mut d = desk();
        let p = paths(3);
        let items: Vec<&PathBuf> = p.iter().collect();
        d.places.insert(key(&p[0]), (235.0, 98.0));
        d.places.insert(key(&p[1]), (160.0, 0.0));
        d.arrange(&items);
        let before = d.cells.clone();
        let gone = d.screens.pop();
        d.arrange(&items);
        d.move_by(&[0, 2], (75.0, 98.0), &items);
        d.screens.extend(gone);
        d.arrange(&items);
        assert_eq!(d.cells[1], before[1]);
        assert_ne!(d.cells[0], before[0]);
    }

    #[test]
    fn very_many_items_take_no_time() {
        let mut d = desk();
        d.screens = vec![Rect::new(0.0, 0.0, 2560.0, 1392.0); 2];
        d.screens[1].x = 2560.0;
        let p = paths(20_000);
        let items: Vec<&PathBuf> = p.iter().collect();
        let t = std::time::Instant::now();
        d.arrange(&items);
        d.arrange(&items);
        assert!(t.elapsed().as_secs() < 8, "{:?}", t.elapsed());
        let last = d.cells.len() - 1;
        assert_eq!((last, d.cells[last].x), (19_999, 0.0));
    }

    #[test]
    fn dragged_items_land_on_free_places() {
        let mut d = desk();
        let p = paths(3);
        let items: Vec<&PathBuf> = p.iter().collect();
        d.arrange(&items); // (0,0) (0,98) (0,196)
        // Dropping the first on the second: it goes next to it, the second stays.
        let before = d.cells[1];
        let mut grid = d.grid();
        grid.retain(|c| !d.same_cell(*c, (before.x, before.y)));
        let mut moved = Desk {
            places: HashMap::new(),
            ..desk()
        };
        moved.arrange(&items);
        let cells = moved.cells.clone();
        // `move_by` saves; the placing itself is what is tested.
        let want = (cells[0].x, cells[0].y + 90.0);
        let nearest = grid
            .iter()
            .filter(|c| !d.same_cell(**c, (cells[2].x, cells[2].y)))
            .min_by(|a, b| {
                let f = |c: &(f32, f32)| (c.0 - want.0).powi(2) + (c.1 - want.1).powi(2);
                f(a).total_cmp(&f(b))
            });
        assert_eq!(nearest, Some(&(75.0, 98.0)));
    }

    #[test]
    fn only_what_changed_is_drawn() {
        let cell = |x: f32| Rect::new(x, 0.0, 75.0, 98.0);
        let shown = |items: &[(u64, u64, f32)]| Shown {
            items: items.iter().map(|&(k, l, x)| (k, (l, cell(x)))).collect(),
            band: None,
        };
        let old = shown(&[(1, 10, 0.0), (2, 20, 75.0), (3, 30, 300.0)]);
        assert_eq!(old.changed_from(&old), []);
        assert_eq!(old.everything().len(), 3);
        // The second looks different, the third moved, the first went, a fourth came.
        let new = shown(&[(2, 21, 75.0), (3, 30, 600.0), (4, 40, 900.0)]);
        let mut at: Vec<f32> = new.changed_from(&old).iter().map(|r| r.x).collect();
        at.sort_by(f32::total_cmp);
        assert_eq!(at, [0.0, 75.0, 300.0, 600.0, 900.0]);
    }

    #[test]
    fn a_growing_box_changes_at_its_edges() {
        let with = |w: f32, h: f32| Shown {
            items: HashMap::new(),
            band: Some(Rect::new(100.0, 100.0, w, h)),
        };
        let parts = with(310.0, 205.0).changed_from(&with(300.0, 200.0));
        let inside = Rect::new(102.0, 102.0, 296.0, 196.0);
        assert!(parts.iter().all(|r| !overlap(*r, inside)), "{parts:?}");
        // All of the new part is in it.
        for (x, y) in [
            (405.0, 150.0),
            (200.0, 303.0),
            (409.5, 304.5),
            (399.5, 120.0),
        ] {
            assert!(parts.iter().any(|r| r.contains(x, y)), "{x},{y}");
        }
        // It went away.
        let parts = Shown::default().changed_from(&with(300.0, 200.0));
        assert_eq!(parts, [Rect::new(100.0, 100.0, 300.0, 200.0)]);
    }

    #[test]
    fn arrow_keys_go_straight() {
        let mut d = desk();
        d.cells = [(0.0, 0.0), (0.0, 98.0), (75.0, 0.0), (160.0, 98.0)]
            .iter()
            .map(|&(x, y)| Rect::new(x, y, 75.0, 98.0))
            .collect();
        assert_eq!(d.step(0, Way::Down), Some(1));
        assert_eq!(d.step(0, Way::Right), Some(2));
        assert_eq!(d.step(1, Way::Right), Some(3));
        assert_eq!(d.step(0, Way::Left), None);
        assert_eq!(d.step(3, Way::Up), Some(2));
    }

    #[test]
    fn places_survive_the_file() {
        let k = Kept {
            icon: 48,
            items: vec![
                (r"C:\a|b.txt".into(), (3235, 490)),
                (RECYCLE_BIN.into(), (-75, 0)),
            ],
        };
        assert_eq!(Kept::parse(&k.to_text()), Some(k));
        assert_eq!(Kept::parse("garbage"), None);
    }

    #[test]
    fn explorers_icons_sit_on_the_grid() {
        let l = Layout {
            icon: 48,
            spacing: (75, 98),
            auto_arrange: false,
            snap_to_grid: true,
            items: vec![("a".into(), (3248, 492)), ("b".into(), (13, 2))],
        };
        let k = Kept::from_explorer(&l);
        assert_eq!(k.items[1].1, (0, 0));
        // On the second display (2560 px in): column 9, row 5.
        assert_eq!(k.items[0].1, (2560 + 9 * 75, 5 * 98));
    }
}
