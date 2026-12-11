//! Columns as wide as they are wanted: their edges can be dragged, and a double click on one
//! makes the column left of it as wide as what is in it. Their titles are dragged to have
//! them in another order. And folders that remember their own
//! view and order (a Folder option), kept in `%LOCALAPPDATA%\CrowShell\files-folders`, one
//! `view|order|up or down|path` per line.

use std::path::{Path, PathBuf};

use crow_win32::Win;

use crate::listing::Sort;
use crate::options::ViewMode;
use crate::{App, COLS_H, COLS_Y, DRAG_START_DIPS, Hit, Model, utf16};

/// How near an edge the mouse takes it (DIPs).
const NEAR: f32 = 5.0;
pub const NARROWEST: f32 = 60.0;
pub const WIDEST: f32 = 600.0;

/// The edge of a column being dragged: which, from where, and how wide it and the column left
/// of it were.
#[derive(Clone, Copy, Debug)]
pub struct Dragged {
    column: Sort,
    left: Option<Sort>,
    from: f32,
    widths: (f32, f32),
}

/// The title of a column that the button went down on: which, where, and whether the column
/// goes with the mouse since.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    column: Sort,
    from: f32,
    moving: bool,
}

impl Model {
    /// Whether the columns shown are the ones that are chosen: those of search results and the
    /// like are always the same.
    fn own_columns(&self) -> bool {
        self.mode == ViewMode::Details && !self.is_special()
    }

    /// A column is dragged to `x`: it changes places with those whose middle that is past.
    fn drag_column(&mut self, size: (f32, f32), column: Sort, x: f32) {
        for _ in 0..Sort::COLUMNS.len() {
            let all = self.columns(size);
            let Some(i) = all.iter().position(|c| c.0 == column) else {
                return;
            };
            let middle = |r: &crow_render::Rect| r.x + r.w / 2.0;
            let next = all.get(i + 1).filter(|(_, r)| x > middle(r));
            // (Before the name there is nothing.)
            let last = (i > 1).then(|| &all[i - 1]).filter(|(_, r)| x < middle(r));
            let (beside, after) = match (next, last) {
                (Some(c), _) => (c.0, 1),
                (_, Some(c)) => (c.0, 0),
                _ => return,
            };
            let order = &mut self.options.columns;
            order.retain(|c| *c != column);
            let at = order.iter().position(|c| *c == beside);
            let at = at.map_or(order.len(), |i| i + after);
            order.insert(at, column);
        }
    }

    /// The column whose left edge a point is on.
    pub(crate) fn edge_at(&self, size: (f32, f32), x: f32, y: f32) -> Option<usize> {
        if !self.mode.rows() || !(COLS_Y..COLS_Y + COLS_H).contains(&y) {
            return None;
        }
        let all = self.columns(size);
        // (The name's begins where the list does.)
        let mut edges = all.iter().enumerate().skip(1);
        edges
            .find(|(_, (_, r))| (x - r.x).abs() <= NEAR)
            .map(|(i, _)| i)
    }

    fn begin_edge(&self, size: (f32, f32), i: usize, from: f32) -> Option<Dragged> {
        let all = self.columns(size);
        let column = all.get(i)?.0;
        // The name takes what the others leave.
        let left = all.get(i.checked_sub(1)?).map(|c| c.0);
        let left = left.filter(|c| *c != Sort::Name);
        let w = |c: Sort| self.options.width(c);
        Some(Dragged {
            column,
            left,
            from,
            widths: (w(column), left.map_or(0.0, w)),
        })
    }

    fn drag_edge(&mut self, d: Dragged, x: f32) {
        // As far as both of them can go.
        let least = match d.left {
            Some(_) => (NARROWEST - d.widths.1).max(d.widths.0 - WIDEST),
            None => d.widths.0 - WIDEST,
        };
        let most = match d.left {
            Some(_) => (d.widths.0 - NARROWEST).min(WIDEST - d.widths.1),
            None => d.widths.0 - NARROWEST,
        };
        let by = (x - d.from).clamp(least.min(0.0), most.max(0.0));
        self.options.set_width(d.column, d.widths.0 - by);
        if let Some(l) = d.left {
            self.options.set_width(l, d.widths.1 + by);
        }
    }

    /// How wide a column has to be for what is in sight.
    fn needed(&self, size: (f32, f32), c: Sort) -> f32 {
        let wide = |t: &str| self.renderer.measure(&utf16(t), &self.st.cell);
        let mut w = self.renderer.measure(&utf16(c.title()), &self.st.col) + 16.0;
        for k in self.visible(size) {
            w = w.max(wide(&self.cell(&self.entries[self.view[k]], c)));
        }
        (w + 30.0).ceil().clamp(NARROWEST, WIDEST)
    }

    /// A double click on the left edge of column `i`.
    fn fit_column(&mut self, size: (f32, f32), i: usize) {
        let all: Vec<Sort> = self.columns(size).iter().map(|c| c.0).collect();
        // For the names there is more room when the others take no more than they need.
        let fit = match i {
            1 => &all[1..],
            i => &all[i - 1..i],
        };
        for c in fit.iter().copied() {
            let w = self.needed(size, c);
            self.options.set_width(c, w);
        }
    }

    /// The view and the order the folder shown has, if folders have their own.
    pub(crate) fn take_look(&mut self) {
        if !self.options.own_views || self.desktop || crate::is_recent(&self.cwd) {
            return;
        }
        let look = looks().into_iter().find(|l| l.is_of(&self.cwd));
        let (mode, sort, descending) = match look {
            Some(l) => (l.mode, l.sort, l.descending),
            None => (self.options.view, Sort::Name, false),
        };
        self.mode = mode;
        (self.sort, self.descending) = (sort, descending);
    }

    /// The view or the order of the folder shown is another one now.
    pub(crate) fn keep_look(&mut self) {
        if !self.options.own_views || self.desktop || crate::is_recent(&self.cwd) {
            return;
        }
        let mut all = looks();
        all.retain(|l| !l.is_of(&self.cwd));
        all.insert(
            0,
            Look {
                mode: self.mode,
                sort: self.sort,
                descending: self.descending,
                path: self.cwd.clone(),
            },
        );
        all.truncate(LOOKS_MOST);
        let text: String = all.iter().map(Look::line).collect();
        if let Some(Err(e)) = file().map(|f| write(&f, &text)) {
            eprintln!("the folder's view isn't kept: {e}");
        }
    }
}

const LOOKS_MOST: usize = 500;

/// How a folder is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Look {
    mode: ViewMode,
    sort: Sort,
    descending: bool,
    path: PathBuf,
}

impl Look {
    fn is_of(&self, p: &Path) -> bool {
        crate::pins::same(&self.path, p)
    }

    fn line(&self) -> String {
        let (mode, sort) = (self.mode.title(), self.sort.title());
        let way = if self.descending { "down" } else { "up" };
        format!("{mode}|{sort}|{way}|{}\n", self.path.display())
    }

    fn parse(line: &str) -> Option<Self> {
        let mut p = line.splitn(4, '|');
        let (mode, sort, way) = (p.next()?, p.next()?, p.next()?);
        let path = p.next().filter(|p| !p.is_empty())?;
        Some(Self {
            mode: ViewMode::ALL.into_iter().find(|m| m.title() == mode)?,
            sort: match sort == Sort::Name.title() {
                true => Sort::Name,
                false => Sort::named(sort)?,
            },
            descending: way == "down",
            path: path.into(),
        })
    }
}

fn file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell");
    Some(dir.join("files-folders"))
}

fn write(f: &Path, text: &str) -> std::io::Result<()> {
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, f)
}

fn looks() -> Vec<Look> {
    let text = file().and_then(|f| std::fs::read_to_string(f).ok());
    let text = text.unwrap_or_default();
    text.lines().filter_map(Look::parse).collect()
}

impl App {
    pub(crate) fn press_edge(&mut self, win: Win, i: usize, x: f32) {
        self.edge = self.model.begin_edge(Self::size(win), i, x);
        if self.edge.is_some() {
            win.set_capture();
        }
    }

    /// Whether an edge is being dragged.
    pub(crate) fn move_edge(&mut self, win: Win, x: f32) -> bool {
        let Some(d) = self.edge else { return false };
        self.model.drag_edge(d, x);
        win.invalidate();
        true
    }

    /// Whether one was.
    pub(crate) fn release_edge(&mut self, win: Win) -> bool {
        let was = self.edge.take().is_some();
        if was {
            win.release_capture();
            self.keep_widths();
        }
        was
    }

    pub(crate) fn press_column(&mut self, win: Win, column: Sort, x: f32) {
        if column != Sort::Name && self.model.own_columns() {
            self.column = Some(Held {
                column,
                from: x,
                moving: false,
            });
            win.set_capture();
        }
    }

    /// Whether a column is being taken elsewhere.
    pub(crate) fn move_column(&mut self, win: Win, x: f32) -> bool {
        let Some(h) = &mut self.column else {
            return false;
        };
        h.moving |= (x - h.from).abs() > DRAG_START_DIPS;
        let h = *h;
        if h.moving {
            self.model.drag_column(Self::size(win), h.column, x);
            self.model.set_hover(Some(Hit::Column(h.column)));
            win.invalidate();
        }
        true
    }

    /// Whether one was (otherwise its title was only clicked).
    pub(crate) fn release_column(&mut self, win: Win) -> bool {
        let Some(h) = self.column.take() else {
            return false;
        };
        win.release_capture();
        if h.moving {
            self.keep_widths();
        }
        h.moving
    }

    pub(crate) fn fit_edge(&mut self, win: Win, i: usize) {
        self.model.fit_column(Self::size(win), i);
        self.keep_widths();
        win.invalidate();
    }

    fn keep_widths(&mut self) {
        if let Err(e) = self.model.options.save() {
            eprintln!("the columns aren't kept: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_dragged() {
        const SIZE: (f32, f32) = (1120.0, 700.0);
        let mut m = Model::empty().unwrap();
        m.options = Default::default();
        m.mode = ViewMode::Details;
        m.cwd = "Z:\\x".into();
        m.refresh_view();
        let at = |m: &Model, i: usize| m.columns(SIZE)[i].1;
        let (a, b, c) = (at(&m, 1), at(&m, 2), at(&m, 3));
        let y = COLS_Y + 5.0;
        assert_eq!(m.edge_at(SIZE, b.x + 2.0, y), Some(2));
        assert_eq!(m.edge_at(SIZE, b.x + 20.0, y), None);
        assert_eq!(m.edge_at(SIZE, b.x, y + 200.0), None);
        // Between two columns: one has what the other gives.
        let d = m.begin_edge(SIZE, 2, b.x).unwrap();
        m.drag_edge(d, b.x + 30.0);
        assert_eq!((at(&m, 2).x, at(&m, 2).w), (b.x + 30.0, b.w - 30.0));
        assert_eq!((at(&m, 1).x, at(&m, 1).w), (a.x, a.w + 30.0));
        assert_eq!(at(&m, 3), c);
        // Not to nothing.
        m.drag_edge(d, b.x + 5000.0);
        assert_eq!(at(&m, 2).w, NARROWEST);
        // At the name.
        let d = m.begin_edge(SIZE, 1, at(&m, 1).x).unwrap();
        m.drag_edge(d, at(&m, 1).x - 40.0);
        assert_eq!(at(&m, 0).right(), at(&m, 1).x);
        m.fit_column(SIZE, 1);
        assert!(at(&m, 1).w < 170.0);
    }

    #[test]
    fn looks_there_and_back() {
        let l = Look {
            mode: ViewMode::Large,
            sort: Sort::Modified,
            descending: true,
            path: r"C:\a | b".into(),
        };
        assert_eq!(Look::parse(l.line().trim_end()), Some(l.clone()));
        let l = Look {
            sort: Sort::Name,
            ..l
        };
        assert_eq!(Look::parse(l.line().trim_end()), Some(l));
        for odd in [
            "",
            "Details",
            "Details|Name|up|",
            "x|Name|up|C:\\",
            "Tiles|x|up|C:\\",
        ] {
            assert_eq!(Look::parse(odd), None, "{odd}");
        }
    }
}
