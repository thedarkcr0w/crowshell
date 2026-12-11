//! The list of what is in a folder: where each thing is in each view, its columns and groups,
//! and drawing them.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;

use crow_render::{Canvas, Image, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, MUTED, RED, TEXT};
use crow_win32::dpi;

use crate::listing::{self, Entry, Sort};
use crate::options::{Group, ViewMode};
use crate::{COLS_H, COLS_Y, Hit, ICON, Model, TILE_GAP, icon_key, utf16};

/// What begins a group.
const HEAD: f32 = 38.0;
/// Room for the boxes to tick.
const BOX: f32 = 26.0;
/// The icon that has the arrow of shortcuts in its corner is at most this big.
const ARROW: f32 = 72.0;
/// The name's column is at least this wide.
const NAME_W: f32 = 220.0;

impl Model {
    // --- geometry ---------------------------------------------------------------------------

    /// Works out where everything goes: after the list changed, or the view.
    pub(crate) fn lay_out(&mut self) {
        self.tops.clear();
        self.heads.clear();
        let grouped = self.options.group != Group::Off && !self.is_special();
        if !self.mode.rows() {
            return;
        }
        let h = self.row_h();
        let now = listing::now();
        let mut y = 0.0;
        let mut last = None;
        for k in 0..self.view.len() {
            if grouped {
                let e = &self.entries[self.view[k]];
                let kind = self.type_text(e);
                let g = listing::group_of(e, self.options.group, &kind, now).1;
                if last.as_ref() != Some(&g) {
                    self.heads.push((y, g.clone()));
                    y += HEAD;
                    last = Some(g);
                }
            }
            self.tops.push(y);
            y += h;
        }
        self.height = y;
    }

    fn row_h(&self) -> f32 {
        match self.mode {
            ViewMode::Details if self.options.compact => 24.0,
            mode => mode.row_h(),
        }
    }

    /// A view with columns of its own: the Recycle Bin, Recent, search results.
    pub(crate) fn is_special(&self) -> bool {
        self.desktop || self.deep.is_some() || crate::is_virtual(&self.cwd)
    }

    pub(crate) fn max_scroll(&self, size: (f32, f32)) -> f32 {
        let content = if crate::is_options(&self.cwd) {
            self.options_height()
        } else if self.mode.rows() {
            self.height
        } else {
            let rows = self.view.len().div_ceil(self.grid_cols(size));
            rows as f32 * (self.mode.tile().1 + TILE_GAP)
        };
        (content - self.table(size).h).max(0.0)
    }

    pub(crate) fn grid_cols(&self, size: (f32, f32)) -> usize {
        let w = self.mode.tile().0;
        (((self.table(size).w + TILE_GAP) / (w + TILE_GAP)) as usize).max(1)
    }

    /// Where item `k` is (before clipping).
    pub(crate) fn tile(&self, k: usize, size: (f32, f32)) -> Rect {
        let none = Rect::new(-1000.0, -1000.0, 0.0, 0.0);
        if self.desktop {
            return self.desk.cells.get(k).copied().unwrap_or(none);
        }
        let t = self.table(size);
        if self.mode.rows() {
            let Some(top) = self.tops.get(k) else {
                return none;
            };
            return Rect::new(t.x, t.y + top - self.scroll, t.w, self.row_h());
        }
        let (w, h) = self.mode.tile();
        let cols = self.grid_cols(size);
        let (row, col) = (k / cols, k % cols);
        // The tiles share what is left over of the width.
        let spare = t.w - cols as f32 * (w + TILE_GAP) + TILE_GAP;
        let step = w + TILE_GAP + (spare / cols as f32).clamp(0.0, 24.0);
        Rect::new(
            t.x + col as f32 * step,
            t.y + row as f32 * (h + TILE_GAP) - self.scroll,
            w,
            h,
        )
    }

    /// The items that may be in sight.
    pub(crate) fn visible(&self, size: (f32, f32)) -> core::ops::Range<usize> {
        let n = self.view.len();
        if self.desktop {
            return 0..n;
        }
        let h = self.table(size).h;
        if self.mode.rows() {
            let row = self.row_h();
            let first = self.tops.partition_point(|y| y + row <= self.scroll);
            let end = self.tops.partition_point(|y| *y < self.scroll + h);
            return first..end.max(first);
        }
        let cols = self.grid_cols(size);
        let step = self.mode.tile().1 + TILE_GAP;
        let first = (self.scroll / step) as usize * cols;
        let end = first + ((h / step) as usize + 2) * cols;
        first.min(n)..end.min(n)
    }

    pub(crate) fn item_at(&self, size: (f32, f32), x: f32, y: f32) -> Option<usize> {
        let mut all = self.visible(size);
        all.find(|&k| self.tile(k, size).contains(x, y))
    }

    /// Scrolls so that item `k` is in sight.
    pub(crate) fn scroll_to(&mut self, k: usize, size: (f32, f32)) {
        let t = self.table(size);
        let r = self.tile(k, size);
        let top = r.y - t.y + self.scroll;
        self.scroll = self
            .scroll
            .clamp((top + r.h - t.h).min(top), top)
            .clamp(0.0, self.max_scroll(size));
    }

    /// Whether a point is in the list (where one is shown), on an item or beside them.
    pub(crate) fn lists(&self, size: (f32, f32), x: f32, y: f32) -> bool {
        let list = !self.desktop && self.analysis.is_none() && !crate::is_options(&self.cwd);
        list && self.table(size).contains(x, y)
    }

    /// Where the name of an item in a row ends.
    pub(crate) fn name_right(&self, e: &Entry, size: (f32, f32)) -> f32 {
        let icon = match self.mode {
            ViewMode::Content => self.mode.thumb(),
            _ => ICON,
        };
        let ticks = if self.options.checkboxes { BOX } else { 0.0 };
        let x = self.main_x() + 10.0 + ticks + icon + 10.0;
        let end = self.columns(size)[0].1.right() - 10.0;
        let name = utf16(self.shown_name(e));
        (x + self.renderer.measure(&name, &self.st.cell)).min(end)
    }

    /// The box to tick of an item.
    fn tick(&self, r: Rect) -> Rect {
        if self.mode.rows() || self.mode == ViewMode::List {
            Rect::new(r.x + 8.0, r.y + (r.h - 18.0) / 2.0, 18.0, 18.0)
        } else {
            Rect::new(r.x + 8.0, r.y + 8.0, 18.0, 18.0)
        }
    }

    /// What the mouse is on in the list.
    pub(crate) fn list_hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if !self.table(size).contains(x, y) {
            return None;
        }
        let k = self.item_at(size, x, y)?;
        if self.options.checkboxes {
            let b = self.tick(self.tile(k, size));
            if b.inset(-6.0, -6.0).contains(x, y) {
                return Some(Hit::Tick(k));
            }
        }
        Some(Hit::Row(k))
    }

    /// Pictures that should be asked for now (in sight, not there, not asked for).
    pub(crate) fn wanted_thumbs(&self, size: (f32, f32)) -> Vec<String> {
        if !self.mode.pictures() {
            return Vec::new();
        }
        self.visible(size)
            .map(|k| {
                let path = &self.entries[self.view[k]].path;
                path.to_string_lossy().into_owned()
            })
            .filter(|p| !self.thumbs.contains_key(p) && !self.pending.contains(p))
            .collect()
    }

    /// Lets go of the thumbnails that are more than two windows away: there may be thousands
    /// in a folder.
    pub(crate) fn drop_far_thumbs(&mut self, size: (f32, f32)) {
        let seen = self.visible(size);
        let room = 2 * seen.len();
        if self.desktop || self.thumbs.len() <= 3 * room + 32 {
            return;
        }
        let near = seen.start.saturating_sub(room)..(seen.end + room).min(self.view.len());
        let path = |k: usize| self.entries[self.view[k]].path.to_string_lossy();
        let near: HashSet<Cow<'_, str>> = near.map(path).collect();
        self.thumbs.retain(|p, _| near.contains(p.as_str()));
    }

    /// Asks for what takes a moment to find out about the files in sight.
    pub(crate) fn want_facts(&mut self, size: (f32, f32)) {
        if self.is_special() || self.error.is_some() {
            return;
        }
        let columns = self.columns(size);
        let slow: Vec<Sort> = columns.iter().map(|c| c.0).filter(|c| c.slow()).collect();
        let sizes = self.options.folder_sizes;
        for k in self.visible(size) {
            let e = &self.entries[self.view[k]];
            for c in &slow {
                if *c == Sort::Owner || !e.is_dir {
                    self.facts.want(&e.path, *c);
                }
            }
            if sizes && e.is_dir {
                self.facts.want(&e.path, Sort::Size);
            }
        }
    }

    // --- columns ----------------------------------------------------------------------------

    /// The columns there is room for.
    pub(crate) fn columns(&self, size: (f32, f32)) -> Vec<(Sort, Rect)> {
        let x = self.main_x();
        let right = self.content_right(size);
        let mut some: Vec<Sort> = if self.in_this_pc() {
            vec![Sort::Type, Sort::Size]
        } else if self.is_special() {
            vec![Sort::Modified, Sort::Type, Sort::Size]
        } else if self.mode == ViewMode::Content {
            vec![Sort::Modified, Sort::Size]
        } else {
            self.options.columns.clone()
        };
        let wide = |c: &[Sort]| c.iter().map(|c| self.options.width(*c)).sum::<f32>();
        while !some.is_empty() && right - x - wide(&some) < NAME_W {
            // What matters least goes first; the size stays longest.
            let at = some.iter().rposition(|c| *c != Sort::Size).unwrap_or(0);
            some.remove(at);
        }
        let mut cx = right - wide(&some);
        let mut out = vec![(Sort::Name, Rect::new(x, COLS_Y, cx - x, COLS_H))];
        for c in some {
            let w = self.options.width(c);
            out.push((c, Rect::new(cx, COLS_Y, w, COLS_H)));
            cx += w;
        }
        out
    }

    fn column_title(&self, sort: Sort) -> &'static str {
        match sort {
            Sort::Modified if self.in_recycle_bin() => "Date deleted",
            Sort::Modified if self.in_recent() => "Opened",
            Sort::Type if self.in_recycle_bin() => "Original location",
            Sort::Type if self.in_this_pc() => "Free space",
            Sort::Size if self.in_this_pc() => "Total size",
            Sort::Type if self.in_recent() || self.deep.is_some() => "Location",
            other => other.title(),
        }
    }

    /// What a column says about an entry.
    pub(crate) fn cell(&self, e: &Entry, column: Sort) -> String {
        match column {
            Sort::Name => e.name.clone(),
            Sort::Modified => date(e.modified),
            Sort::Created => date(e.created),
            Sort::Opened => date(e.opened),
            Sort::Type => self.type_text(e),
            Sort::Attributes => attributes(e.attrs),
            Sort::Size => match e.size {
                Some(n) => listing::size_text(n),
                None => {
                    let known = self.facts.get(&e.path, Sort::Size);
                    let n = known.and_then(|t| t.parse().ok());
                    n.map(listing::size_text).unwrap_or_default()
                }
            },
            slow => self.facts.get(&e.path, slow).unwrap_or_default().into(),
        }
    }

    /// A file's name as it is shown.
    pub(crate) fn shown_name<'a>(&self, e: &'a Entry) -> &'a str {
        let hide = !self.options.extensions && !e.is_dir && !self.desktop;
        match e.name.rfind('.') {
            // Only those of a kind that is known: otherwise it would be a riddle.
            Some(i) if hide && i > 0 && self.types.contains_key(&e.ext()) => &e.name[..i],
            _ => &e.name,
        }
    }

    // --- drawing ----------------------------------------------------------------------------

    pub(crate) fn draw_list(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let t = self.table(size);
        self.rename_at.set(Rect::default());
        if self.mode.rows() {
            self.draw_columns(c, size);
        }
        c.fill_rect(Rect::new(t.x, t.y - 1.0, t.w, 1.0), BORDER);
        if let Some(err) = &self.error {
            c.text(&utf16(err), &self.st.empty, t, RED);
        } else if self.view.is_empty() {
            let t2 = match (self.query.is_empty(), self.view.len(), self.entries.len()) {
                (true, ..)
                    if self.reading.is_some() || self.phone.is_some() || self.place.is_new() =>
                {
                    "One moment…"
                }
                (true, _, 0) if self.cwd.as_os_str() == crate::phone::ROOT => {
                    "No phone or camera is plugged in."
                }
                (true, _, 0) if self.cwd.components().count() == 2 && self.on_phone() => {
                    "Nothing is here. Is it unlocked, and set to transfer files?"
                }
                (true, 0, 1..) => "There is nothing of that kind here.",
                (true, ..) => "This folder is empty.",
                (false, ..) => "No items match.",
            };
            c.text(&utf16(t2), &self.st.empty, t, MUTED);
        } else {
            c.clip(t, |c| {
                if self.mode.rows() {
                    self.draw_rows(c, size);
                } else {
                    self.draw_grid(c, size);
                }
                self.draw_asked(c, t);
            });
        }
        self.draw_band(c, size);
        // A drag from elsewhere would drop into the folder shown: outline the list.
        if self.drop_hover.as_ref() == Some(&self.cwd) {
            c.stroke_round_rect(t.inset(1.0, 1.0), 10.0, ACCENT, 2.0);
        }
    }

    fn draw_columns(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        for (sort, r) in self.columns(size) {
            if self.hover == Some(Hit::Column(sort)) {
                c.fill_round_rect(r.inset(0.0, 2.0), 8.0, CARD);
            }
            let arrow = match (self.sort == sort, self.descending) {
                (true, true) => " \u{2193}",
                (true, false) => " \u{2191}",
                _ => "",
            };
            let t = utf16(&format!("{}{arrow}", self.column_title(sort)));
            let color = if self.sort == sort { TEXT } else { MUTED };
            if sort == Sort::Size {
                let at = Rect::new(r.x, r.y, r.w - 12.0, r.h);
                c.text(&t, &self.st.col_r, at, color);
            } else {
                let at = Rect::new(r.x + 12.0, r.y, r.w - 12.0, r.h);
                c.text(&t, &self.st.col, at, color);
            }
        }
        if let Some(Hit::Edge(i)) = self.hover
            && let Some((_, r)) = self.columns(size).get(i)
        {
            c.fill_rect(Rect::new(r.x - 0.5, r.y + 6.0, 1.0, r.h - 12.0), MUTED);
        }
    }

    /// What lies under an item: selected, hovered, or dropped on.
    fn draw_back(&self, c: &mut Canvas<'_>, k: usize, r: Rect, radius: f32) {
        let hover = matches!(self.hover, Some(Hit::Row(h) | Hit::Tick(h)) if h == k);
        if self.drop_hover.as_ref() == self.path_at(k) {
            c.fill_round_rect(r, radius, ACCENT.with_alpha(0.25));
            c.stroke_round_rect(r.inset(0.75, 0.75), radius - 0.75, ACCENT, 1.5);
        } else if self.is_sel(k) {
            c.fill_round_rect(r, radius, SELECTED);
        } else if hover {
            c.fill_round_rect(r, radius, CARD_HOVER);
        }
        // Where the keys are, when that isn't selected itself (Ctrl and the arrow keys).
        if self.selected == Some(k) && !self.is_sel(k) {
            c.stroke_round_rect(r.inset(0.5, 0.5), radius - 0.5, MUTED, 1.0);
        }
    }

    fn draw_tick(&self, c: &mut Canvas<'_>, k: usize, r: Rect) {
        let hover = matches!(self.hover, Some(Hit::Row(h) | Hit::Tick(h)) if h == k);
        let on = self.is_sel(k);
        if !self.options.checkboxes || !(on || hover || self.mode.rows()) {
            return;
        }
        let b = self.tick(r);
        if on {
            c.fill_round_rect(b, 5.0, ACCENT);
            c.text(&utf16("\u{E73E}"), &self.st.glyph_small, b, TEXT);
        } else {
            c.fill_round_rect(b, 5.0, CARD);
            c.stroke_round_rect(
                b.inset(0.5, 0.5),
                4.5,
                if hover { MUTED } else { FAINT },
                1.0,
            );
        }
    }

    fn faded(&self, e: &Entry) -> f32 {
        if self.cut.contains(&e.path) {
            0.45
        } else {
            1.0
        }
    }

    /// The little picture of an entry: its own, or its type's.
    fn draw_icon(&self, c: &mut Canvas<'_>, e: &Entry, r: Rect, picture: bool) {
        let faded = self.faded(e);
        if picture {
            let path = e.path.to_string_lossy();
            if let Some(Some(img)) = self.thumbs.get(path.as_ref()) {
                picture_in(c, img, r, faded);
                return self.draw_arrow(c, e, r);
            }
        }
        match self.icons.get(&icon_key(e)) {
            Some(Some(img)) => {
                // Icons are small: in a big place, in its middle.
                let s = if r.w > 64.0 { 48.0 } else { r.w };
                let at = Rect::new(r.x + (r.w - s) / 2.0, r.y + (r.h - s) / 2.0, s, s);
                c.image(img, at, faded);
                self.draw_arrow(c, e, at);
            }
            _ => {
                let g = if e.is_dir { "\u{E8B7}" } else { "\u{E7C3}" };
                c.text(&utf16(g), &self.st.glyph, r, MUTED);
            }
        }
    }

    /// The arrow on a shortcut's icon, where that is wanted.
    fn draw_arrow(&self, c: &mut Canvas<'_>, e: &Entry, r: Rect) {
        if let (true, Some(img)) = (self.options.arrows, &self.arrow.1)
            && matches!(e.ext().as_str(), "lnk" | "url")
        {
            // It doesn't grow with the biggest pictures.
            let s = r.w.min(ARROW);
            let at = Rect::new(r.x, r.bottom() - s, s, s);
            c.photo(img, at, self.faded(e), false);
        }
    }

    /// Reads the arrow of shortcuts, for icons as big as they are in this view.
    pub(crate) fn ensure_arrow(&mut self, d: u32) {
        let dips = if self.mode.pictures() {
            self.mode.thumb()
        } else {
            ICON
        };
        let px = dpi::to_px(dips.min(ARROW), d).max(16) as u32;
        if !self.options.arrows || self.arrow.0 == px {
            return;
        }
        let icon = crow_win32::icon::shortcut_arrow(px);
        let img = icon.and_then(|i| self.renderer.image_from_icon(&i).ok());
        self.arrow = (px, img);
    }

    /// The name of an item, or the box it is being changed in.
    fn draw_name(&self, c: &mut Canvas<'_>, e: &Entry, r: Rect, centered: bool) {
        if let Some(n) = self.rename.as_ref().filter(|n| n.is(&e.path)) {
            let h = r.h.min(26.0);
            let f = Rect::new(r.x - 4.0, r.y + (r.h - h) / 2.0, r.w.max(120.0), h);
            self.rename_at.set(f);
            return self.draw_rename(c, f, &n.edit);
        }
        let dim = e.hidden || self.faded(e) < 1.0;
        let style = if centered {
            &self.st.tile
        } else {
            &self.st.cell
        };
        const COMPRESSED: u32 = 0x800;
        const ENCRYPTED: u32 = 0x4000;
        let color = match e.attrs {
            _ if dim => MUTED,
            a if self.options.colored && a & ENCRYPTED != 0 => crow_theme::GREEN,
            a if self.options.colored && a & COMPRESSED != 0 => ACCENT,
            _ => TEXT,
        };
        c.text(&utf16(self.shown_name(e)), style, r, color);
    }

    fn draw_rows(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let t = self.table(size);
        for (i, (y, label)) in self.heads.iter().enumerate() {
            let y = t.y + y - self.scroll;
            if y > t.bottom() || y + HEAD < t.y {
                continue;
            }
            let x = t.x + 10.0;
            let w = self.renderer.measure(&utf16(label), &self.st.col);
            let at = Rect::new(x, y + 8.0, w + 2.0, HEAD - 10.0);
            c.text(&utf16(label), &self.st.col, at, ACCENT);
            // How many there are.
            let from = self.tops.partition_point(|top| top < &self.heads[i].0);
            let next = self.heads.get(i + 1).map_or(f32::MAX, |h| h.0);
            let n = self.tops.partition_point(|top| *top < next) - from;
            let at = Rect::new(at.right() + 8.0, at.y, 60.0, at.h);
            c.text(&utf16(&n.to_string()), &self.st.status, at, FAINT);
            let line = Rect::new(
                at.x + 30.0,
                y + 8.0 + at.h / 2.0,
                t.right() - at.x - 40.0,
                1.0,
            );
            c.fill_rect(line, BORDER);
        }
        let cols = self.columns(size);
        let end = cols.get(1).map_or(t.right(), |c| c.1.x);
        let content = self.mode == ViewMode::Content;
        let icon = if content { self.mode.thumb() } else { ICON };
        let ticks = if self.options.checkboxes { BOX } else { 0.0 };
        for k in self.visible(size) {
            let e = &self.entries[self.view[k]];
            let r = self.tile(k, size);
            self.draw_back(c, k, r.inset(0.0, 1.0), 8.0);
            self.draw_tick(c, k, r);
            let ir = Rect::new(r.x + 10.0 + ticks, r.y + (r.h - icon) / 2.0, icon, icon);
            self.draw_icon(c, e, ir, content);
            let x = ir.right() + 10.0;
            let w = (end - x - 10.0).max(60.0);
            if content {
                let at = Rect::new(x, r.y + 8.0, w, 22.0);
                self.draw_name(c, e, at, false);
                let sub = utf16(&self.type_text(e));
                let at = Rect::new(x, r.y + 30.0, w, 18.0);
                c.text(&sub, &self.st.status, at, MUTED);
            } else {
                self.draw_name(c, e, Rect::new(x, r.y, w, r.h), false);
            }
            for (column, col) in &cols[1..] {
                let t = utf16(&self.cell(e, *column));
                if *column == Sort::Size {
                    let at = Rect::new(col.x, r.y, col.w - 12.0, r.h);
                    c.text(&t, &self.st.cell_r, at, MUTED);
                } else {
                    let at = Rect::new(col.x + 12.0, r.y, col.w - 16.0, r.h);
                    c.text(&t, &self.st.cell, at, MUTED);
                }
            }
        }
    }

    fn draw_grid(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let thumb = self.mode.thumb();
        let ticks = self.options.checkboxes;
        for k in self.visible(size) {
            let e = &self.entries[self.view[k]];
            let r = self.tile(k, size);
            match self.mode {
                ViewMode::List => {
                    self.draw_back(c, k, r, 7.0);
                    let shift = if ticks { BOX } else { 0.0 };
                    let ir = Rect::new(r.x + 8.0 + shift, r.y + (r.h - thumb) / 2.0, thumb, thumb);
                    self.draw_icon(c, e, ir, false);
                    let x = ir.right() + 8.0;
                    let at = Rect::new(x, r.y, r.right() - x - 6.0, r.h);
                    self.draw_name(c, e, at, false);
                }
                ViewMode::Tiles => {
                    self.draw_back(c, k, r, 10.0);
                    let ir = Rect::new(r.x + 10.0, r.y + (r.h - thumb) / 2.0, thumb, thumb);
                    self.draw_icon(c, e, ir, true);
                    let x = ir.right() + 12.0;
                    let w = r.right() - x - 8.0;
                    let lines = [self.type_text(e), self.cell(e, Sort::Size)];
                    let mut y = r.y + 8.0;
                    self.draw_name(c, e, Rect::new(x, y, w, 18.0), false);
                    for t in lines {
                        y += 18.0;
                        let at = Rect::new(x, y, w, 16.0);
                        c.text(&utf16(&t), &self.st.status, at, MUTED);
                    }
                }
                _ => {
                    self.draw_back(c, k, r, 12.0);
                    let area = Rect::new(r.x + (r.w - thumb) / 2.0, r.y + 10.0, thumb, thumb);
                    self.draw_icon(c, e, area, true);
                    let at = Rect::new(r.x + 6.0, area.bottom() + 6.0, r.w - 12.0, 22.0);
                    self.draw_name(c, e, at, true);
                }
            }
            self.draw_tick(c, k, r);
        }
    }

    /// Selects the entry whose name begins with what was typed, from `from` on.
    pub(crate) fn find_name(&self, typed: &str, from: usize) -> Option<usize> {
        let n = self.view.len();
        let typed = typed.to_lowercase();
        (0..n).map(|i| (from + i) % n).find(|&k| {
            let e = &self.entries[self.view[k]];
            e.lower().starts_with(&typed)
        })
    }

    /// Another order, for the folder shown.
    pub(crate) fn sort_by(&mut self, sort: Sort) {
        if self.sort == sort {
            self.descending = !self.descending;
        } else {
            self.sort = sort;
            self.descending = matches!(
                sort,
                Sort::Modified | Sort::Created | Sort::Opened | Sort::Size
            );
        }
        self.keep_look();
        // Everything has to be known to be put in order.
        let slow = sort.slow() || sort == Sort::Size && self.options.folder_sizes;
        if slow && !self.is_special() {
            let some: Vec<PathBuf> = self
                .entries
                .iter()
                .filter(|e| sort == Sort::Owner || e.is_dir == (sort == Sort::Size))
                .map(|e| e.path.clone())
                .collect();
            for p in some {
                self.facts.want(&p, sort);
            }
        }
        self.view_again();
    }

    /// Something was found out about files.
    pub(crate) fn hear_facts(&mut self) {
        let by_them = self.sort.slow() || self.sort == Sort::Size;
        if !self.facts.take() || !by_them || !self.facts.worth_sorting() {
            return;
        }
        let keep = self.selected_entry().map(|e| e.path.clone());
        self.refresh_view();
        self.selected =
            keep.and_then(|p| self.view.iter().position(|&i| self.entries[i].path == p));
    }
}

fn date(t: Option<u64>) -> String {
    let Some(t) = t.and_then(crow_win32::clock::from_file_time) else {
        return String::new();
    };
    format!(
        "{}  {}",
        String::from_utf16_lossy(&t.date_short()),
        String::from_utf16_lossy(&t.time_short())
    )
}

/// "RHA" as Windows writes attributes. (Pure; unit tested.)
fn attributes(a: u32) -> String {
    let all = [
        (0x1, 'R'),
        (0x2, 'H'),
        (0x4, 'S'),
        (0x20, 'A'),
        (0x800, 'C'),
        (0x4000, 'E'),
        (0x400, 'L'),
    ];
    let on = all.iter().filter(|(bit, _)| a & bit != 0);
    on.map(|(_, c)| *c).collect()
}

/// A picture at the bottom of a place, as big as fits; small ones stay as they are.
fn picture_in(c: &mut Canvas<'_>, img: &Image, r: Rect, opacity: f32) {
    let (w, h) = img.size();
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let s = (r.w / w).min(r.h / h);
    let (w, h) = (w * s, h * s);
    let y = if r.w > 64.0 {
        r.bottom() - h
    } else {
        r.y + (r.h - h) / 2.0
    };
    let at = Rect::new(r.x + (r.w - w) / 2.0, y, w, h);
    c.image(img, at, opacity);
}

#[cfg(test)]
mod tests {
    #[test]
    fn attributes_as_letters() {
        assert_eq!(super::attributes(0x23), "RHA");
        assert_eq!(super::attributes(0x10), "");
    }
}
