//! A sortable, searchable table with a detail pane (Tasks: Services, Startup; Settings: Apps).
//! The owner fills rows and describes the pane of the selected row; this draws and hit-tests.

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, FONT, MUTED, TEXT};

const COLS_H: f32 = 32.0;
const ROW_H: f32 = 34.0;
const PANE_W: f32 = 340.0;
const BUTTON_H: f32 = 34.0;
/// The flexible (name) column keeps at least this width.
const MIN_FILL: f32 = 220.0;

pub struct Col {
    pub title: &'static str,
    /// Width in DIPs; 0 takes the space left (one such column).
    pub width: f32,
    pub right: bool,
    /// Sort largest first when this column is first clicked.
    pub desc_first: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Num(i64),
    Text(String),
}

pub struct Row {
    pub key: String,
    pub cells: Vec<String>,
    /// One per column.
    pub sort: Vec<Key>,
    /// A status dot before the first cell.
    pub dot: Option<Color>,
    /// Lowercase text the search matches.
    pub search: String,
    /// Executable or file for the row icon.
    pub icon: Option<String>,
}

/// What the pane shows for the selected row.
pub struct Pane {
    pub title: String,
    pub subtitle: String,
    pub facts: Vec<(&'static str, String)>,
    pub body: Option<String>,
    pub actions: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Column(usize),
    Row(usize),
    Action(usize),
}

struct Styles {
    col: TextStyle,
    col_r: TextStyle,
    cell: TextStyle,
    cell_r: TextStyle,
    title: TextStyle,
    label: TextStyle,
    value: TextStyle,
    body: TextStyle,
    button: TextStyle,
    empty: TextStyle,
}

pub struct Table {
    pub cols: Vec<Col>,
    rows: Vec<Row>,
    /// Rows shown (filtered, sorted), as indices into `rows`.
    view: Vec<usize>,
    sort: usize,
    desc: bool,
    query: String,
    pub selected: Option<String>,
    pub hover: Option<Hit>,
    /// Rows have icons: the first column keeps room for one on every row.
    pub icon_column: bool,
    /// The owner shows the selected row in a place of its own; the table has no pane.
    pub own_pane: bool,
    scroll: f32,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Table {
    pub fn new(r: &Renderer, cols: Vec<Col>, sort: usize, desc: bool) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            cols,
            rows: Vec::new(),
            view: Vec::new(),
            sort,
            desc,
            query: String::new(),
            selected: None,
            hover: None,
            icon_column: false,
            own_pane: false,
            scroll: 0.0,
            st: Styles {
                col: r.text_style(FONT, 11.5, S, Align::Leading)?,
                col_r: r.text_style(FONT, 11.5, S, Align::Trailing)?,
                cell: r.text_style(FONT, 12.5, N, Align::Leading)?,
                cell_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
                title: r.text_style(FONT, 15.0, S, Align::Leading)?,
                label: r.text_style(FONT, 11.5, N, Align::Leading)?,
                value: r.text_style(FONT, 12.0, N, Align::Leading)?.wrapped()?,
                body: r.text_style(FONT, 12.0, N, Align::Leading)?.wrapped()?,
                button: r.text_style(FONT, 12.5, S, Align::Center)?,
                empty: r.text_style(FONT, 13.0, N, Align::Center)?,
            },
        })
    }

    /// Replaces the rows, keeping the selection, sort, search and scroll.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.refresh();
    }

    pub fn set_query(&mut self, q: &str) {
        if self.query != q {
            self.query = q.to_lowercase();
            self.scroll = 0.0;
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        let q = &self.query;
        let mut v: Vec<usize> = (0..self.rows.len())
            .filter(|&i| q.is_empty() || self.rows[i].search.contains(q.as_str()))
            .collect();
        let (s, rows) = (self.sort, &self.rows);
        v.sort_by(|&a, &b| {
            let o = rows[a].sort.get(s).cmp(&rows[b].sort.get(s));
            let o = if self.desc { o.reverse() } else { o };
            o.then_with(|| rows[a].sort.first().cmp(&rows[b].sort.first()))
        });
        self.view = v;
    }

    /// The column it is sorted by, and whether the largest comes first.
    pub fn order(&self) -> (usize, bool) {
        (self.sort, self.desc)
    }

    pub fn set_order(&mut self, column: usize, desc: bool) {
        if column < self.cols.len() {
            (self.sort, self.desc) = (column, desc);
            self.refresh();
        }
    }

    pub fn total(&self) -> usize {
        self.rows.len()
    }

    pub fn selected_row(&self) -> Option<&Row> {
        let k = self.selected.as_ref()?;
        self.rows.iter().find(|r| &r.key == k)
    }

    /// Rows about to be drawn (for icon loading).
    pub fn visible(&self, area: Rect) -> impl Iterator<Item = &Row> {
        let first = (self.scroll / ROW_H) as usize;
        let n = (area.h / ROW_H) as usize + 2;
        self.view.iter().skip(first).take(n).map(|&i| &self.rows[i])
    }

    fn split(&self, area: Rect) -> (Rect, Option<Rect>) {
        if !self.own_pane && self.selected_row().is_some() {
            let pane = Rect::new(area.right() - PANE_W, area.y, PANE_W, area.h - 10.0);
            (
                Rect::new(area.x, area.y, area.w - PANE_W - 12.0, area.h),
                Some(pane),
            )
        } else {
            (area, None)
        }
    }

    /// Column rectangles. When the flexible column would get less than [`MIN_FILL`], others
    /// are dropped from the right (they get zero width and are not drawn), but the first one.
    fn col_rects(&self, t: Rect) -> Vec<Rect> {
        let mut shown = vec![true; self.cols.len()];
        let fixed = |shown: &[bool]| -> f32 {
            let cols = self.cols.iter().zip(shown).filter(|c| *c.1);
            cols.map(|c| c.0.width).sum()
        };
        while t.w - fixed(&shown) < MIN_FILL {
            let last = (1..self.cols.len()).rfind(|&i| shown[i] && self.cols[i].width > 0.0);
            let Some(i) = last else { break };
            shown[i] = false;
        }
        let fill = (t.w - fixed(&shown)).max(80.0);
        let mut x = t.x;
        self.cols
            .iter()
            .zip(shown)
            .map(|(c, shown)| {
                let w = if !shown {
                    0.0
                } else if c.width == 0.0 {
                    fill
                } else {
                    c.width
                };
                let r = Rect::new(x, t.y, w, COLS_H);
                x += w;
                r
            })
            .collect()
    }

    fn actions(&self, pane: Rect, n: usize) -> Vec<Rect> {
        (0..n)
            .map(|i| {
                Rect::new(
                    pane.x + 16.0,
                    pane.bottom() - 16.0 - (n - i) as f32 * (BUTTON_H + 8.0) + 8.0,
                    pane.w - 32.0,
                    BUTTON_H,
                )
            })
            .collect()
    }

    pub fn hit(&self, area: Rect, pane: Option<&Pane>, x: f32, y: f32) -> Option<Hit> {
        let (t, p) = self.split(area);
        if let (Some(p), Some(pane)) = (p, pane) {
            if let Some(i) = self
                .actions(p, pane.actions.len())
                .iter()
                .position(|r| r.contains(x, y))
            {
                return Some(Hit::Action(i));
            }
            if p.contains(x, y) {
                return None;
            }
        }
        if let Some(i) = self
            .col_rects(t)
            .iter()
            .position(|r| r.w > 0.0 && r.contains(x, y))
        {
            return Some(Hit::Column(i));
        }
        let body = Rect::new(t.x, t.y + COLS_H, t.w, t.h - COLS_H);
        if body.contains(x, y) {
            let i = ((y - body.y + self.scroll) / ROW_H) as usize;
            return (i < self.view.len()).then_some(Hit::Row(i));
        }
        None
    }

    /// Handles a click on a column or row; actions are the owner's.
    pub fn click(&mut self, hit: Hit) {
        match hit {
            Hit::Column(c) => {
                if self.sort == c {
                    self.desc = !self.desc;
                } else {
                    self.sort = c;
                    self.desc = self.cols[c].desc_first;
                }
                self.refresh();
            }
            Hit::Row(i) => {
                if let Some(&k) = self.view.get(i) {
                    let key = self.rows[k].key.clone();
                    self.selected = if self.selected.as_ref() == Some(&key) {
                        None
                    } else {
                        Some(key)
                    };
                }
            }
            Hit::Action(_) => {}
        }
    }

    pub fn wheel(&mut self, notches: f32, area: Rect) {
        let max = (self.view.len() as f32 * ROW_H - (area.h - COLS_H)).max(0.0);
        self.scroll = (self.scroll - crow_win32::wheel::by(notches, ROW_H * 3.0, area.h - COLS_H))
            .clamp(0.0, max);
    }

    /// The selected row and a place in it, when it is seen whole in a table drawn in `area`:
    /// where the menu key opens its menu.
    pub fn selected_at(&self, area: Rect) -> Option<(Hit, (f32, f32))> {
        let k = self.selected.as_ref()?;
        let i = self.view.iter().position(|&i| &self.rows[i].key == k)?;
        let (t, _) = self.split(area);
        let body = Rect::new(t.x, t.y + COLS_H, t.w, t.h - COLS_H);
        let y = body.y + i as f32 * ROW_H - self.scroll;
        let whole = y >= body.y && y + ROW_H <= body.bottom();
        whole.then_some((Hit::Row(i), (t.x + t.w / 3.0, y + ROW_H / 2.0)))
    }

    /// Moves the selection by `step` rows and keeps it in view.
    pub fn step(&mut self, step: isize, area: Rect) {
        if self.view.is_empty() {
            return;
        }
        let cur = self
            .selected
            .as_ref()
            .and_then(|k| self.view.iter().position(|&i| &self.rows[i].key == k));
        let next = match cur {
            Some(c) => (c as isize + step).clamp(0, self.view.len() as isize - 1) as usize,
            None => 0,
        };
        self.selected = Some(self.rows[self.view[next]].key.clone());
        let h = area.h - COLS_H;
        let y = next as f32 * ROW_H;
        if y < self.scroll {
            self.scroll = y;
        } else if y + ROW_H > self.scroll + h {
            self.scroll = y + ROW_H - h;
        }
    }

    pub fn draw<'i>(
        &self,
        c: &mut Canvas<'_>,
        r: &Renderer,
        area: Rect,
        pane: Option<&Pane>,
        icon: &dyn Fn(&str) -> Option<&'i Image>,
    ) {
        let (t, p) = self.split(area);
        let cols = self.col_rects(t);
        for (i, (col, r)) in self.cols.iter().zip(&cols).enumerate() {
            if r.w <= 0.0 {
                continue;
            }
            if self.hover == Some(Hit::Column(i)) {
                c.fill_round_rect(r.inset(0.0, 2.0), 8.0, CARD);
            }
            let arrow = match (self.sort == i, self.desc) {
                (true, true) => " \u{2193}",
                (true, false) => " \u{2191}",
                _ => "",
            };
            let label = utf16(&format!("{}{arrow}", col.title));
            let color = if self.sort == i { TEXT } else { MUTED };
            if col.right {
                c.text(
                    &label,
                    &self.st.col_r,
                    Rect::new(r.x, r.y, r.w - 12.0, r.h),
                    color,
                );
            } else {
                c.text(
                    &label,
                    &self.st.col,
                    Rect::new(r.x + 12.0, r.y, r.w - 12.0, r.h),
                    color,
                );
            }
        }
        let body = Rect::new(t.x, t.y + COLS_H, t.w, t.h - COLS_H);
        c.fill_rect(Rect::new(body.x, body.y - 1.0, body.w, 1.0), BORDER);
        if self.view.is_empty() {
            let msg = if self.query.is_empty() {
                "Nothing to show."
            } else {
                "No items match."
            };
            c.text(&utf16(msg), &self.st.empty, body, MUTED);
        }
        c.clip(body, |c| {
            let first = (self.scroll / ROW_H) as usize;
            let n = (body.h / ROW_H) as usize + 2;
            for (k, &ri) in self.view.iter().enumerate().skip(first).take(n) {
                let row = &self.rows[ri];
                let y = body.y + k as f32 * ROW_H - self.scroll;
                let rr = Rect::new(body.x, y + 1.0, body.w, ROW_H - 2.0);
                if self.selected.as_ref() == Some(&row.key) {
                    c.fill_round_rect(rr, 8.0, SELECTED);
                } else if self.hover == Some(Hit::Row(k)) {
                    c.fill_round_rect(rr, 8.0, CARD_HOVER);
                }
                for (i, (col, r)) in self.cols.iter().zip(&cols).enumerate() {
                    if r.w <= 0.0 {
                        continue;
                    }
                    let text = row.cells.get(i).map(String::as_str).unwrap_or("");
                    let cell = Rect::new(r.x, y, r.w, ROW_H);
                    if col.right {
                        c.text(
                            &utf16(text),
                            &self.st.cell_r,
                            Rect::new(cell.x, y, cell.w - 12.0, ROW_H),
                            TEXT,
                        );
                        continue;
                    }
                    let mut x = cell.x + 12.0;
                    if i == 0 {
                        if self.icon_column {
                            if let Some(img) = row.icon.as_deref().and_then(icon) {
                                let ir = Rect::new(x, y + (ROW_H - 20.0) / 2.0, 20.0, 20.0);
                                c.image(img, ir, 1.0);
                            }
                            x += 28.0;
                        }
                        if let Some(d) = row.dot {
                            c.fill_ellipse(x + 4.0, y + ROW_H / 2.0, 4.0, 4.0, d);
                            x += 16.0;
                        }
                    }
                    let color = if i == 0 { TEXT } else { MUTED };
                    c.text(
                        &utf16(text),
                        &self.st.cell,
                        Rect::new(x, y, (cell.right() - x - 8.0).max(0.0), ROW_H),
                        color,
                    );
                }
            }
        });

        let (Some(p), Some(pane)) = (p, pane) else {
            return;
        };
        c.fill_round_rect(p, 14.0, CARD);
        c.stroke_round_rect(p.inset(0.5, 0.5), 13.5, BORDER, 1.0);
        let x = p.x + 16.0;
        let w = p.w - 32.0;
        c.text(
            &utf16(&pane.title),
            &self.st.title,
            Rect::new(x, p.y + 14.0, w, 24.0),
            TEXT,
        );
        c.text(
            &utf16(&pane.subtitle),
            &self.st.label,
            Rect::new(x, p.y + 38.0, w, 18.0),
            MUTED,
        );
        let buttons = self.actions(p, pane.actions.len());
        let limit = buttons.first().map_or(p.bottom() - 16.0, |b| b.y - 10.0);
        let mut y = p.y + 70.0;
        for (label, value) in &pane.facts {
            if y + 34.0 > limit {
                break;
            }
            c.text(
                &utf16(label),
                &self.st.label,
                Rect::new(x, y, w, 16.0),
                FAINT,
            );
            // Long values (paths) wrap, up to three lines.
            let vh = r
                .measure_height(&utf16(value), &self.st.value, w)
                .clamp(16.0, 3.0 * 16.5)
                .ceil();
            c.text(
                &utf16(value),
                &self.st.value,
                Rect::new(x, y + 17.0, w, vh),
                TEXT,
            );
            y += 17.0 + vh + 9.0;
        }
        if let Some(b) = &pane.body
            && y + 20.0 < limit
        {
            c.fill_rect(Rect::new(x, y, w, 1.0), BORDER);
            c.text(
                &utf16(b),
                &self.st.body,
                Rect::new(x, y + 10.0, w, limit - y - 10.0),
                MUTED,
            );
        }
        for (i, (r, label)) in buttons.iter().zip(&pane.actions).enumerate() {
            let hover = self.hover == Some(Hit::Action(i));
            let bg = if i == 0 {
                if hover {
                    ACCENT.with_alpha(0.85)
                } else {
                    ACCENT.with_alpha(0.7)
                }
            } else if hover {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.08)
            };
            c.fill_round_rect(*r, 9.0, bg);
            c.text(&utf16(label), &self.st.button, *r, TEXT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flexible_column_is_not_dropped() {
        let col = |width| Col {
            title: "",
            width,
            right: false,
            desc_first: false,
        };
        let r = Renderer::new().unwrap();
        let widths = |cols: Vec<Col>, w: f32| -> Vec<f32> {
            let t = Table::new(&r, cols, 0, false).unwrap();
            let rects = t.col_rects(Rect::new(0.0, 0.0, w, 400.0));
            rects.iter().map(|r| r.w).collect()
        };
        let first = || vec![col(0.0), col(190.0), col(128.0)];
        assert_eq!(widths(first(), 600.0), [282.0, 190.0, 128.0]);
        assert_eq!(widths(first(), 500.0), [310.0, 190.0, 0.0]);
        assert_eq!(widths(first(), 300.0), [300.0, 0.0, 0.0]);
        let last = || vec![col(200.0), col(190.0), col(0.0)];
        assert_eq!(widths(last(), 700.0), [200.0, 190.0, 310.0]);
        assert_eq!(widths(last(), 602.0), [200.0, 0.0, 402.0]);
        assert_eq!(widths(last(), 300.0), [200.0, 0.0, 100.0]);
    }

    #[test]
    fn the_menu_key_finds_the_selected_row() {
        let r = Renderer::new().unwrap();
        let col = Col {
            title: "",
            width: 0.0,
            right: false,
            desc_first: false,
        };
        let mut t = Table::new(&r, vec![col], 0, false).unwrap();
        t.own_pane = true;
        let row = |i: usize| Row {
            key: format!("{i:03}"),
            cells: vec![format!("{i:03}")],
            sort: vec![Key::Text(format!("{i:03}"))],
            dot: None,
            search: String::new(),
            icon: None,
        };
        t.set_rows((0..100).map(row).collect());
        let area = Rect::new(0.0, 0.0, 400.0, 300.0);
        assert_eq!(t.selected_at(area), None);
        t.step(3, area);
        let (hit, (x, y)) = t.selected_at(area).unwrap();
        assert_eq!(t.hit(area, None, x, y), Some(hit));
        // Out of sight.
        t.selected = Some("090".into());
        assert_eq!(t.selected_at(area), None);
    }
}
