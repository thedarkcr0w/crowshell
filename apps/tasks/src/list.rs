//! The process lists (Processes, Users, Details, App history): column headers with totals,
//! rows with load-shaded cells, expandable groups, and the detail pane of the selection.

use crow_render::{Canvas, Color, Rect};
use crow_theme::window::SELECTED;
use crow_theme::{ACCENT, FAINT, GREEN, MUTED, RED, TEXT};

use crate::chrome::{FIELD, HOVER, LAYER_BORDER, PRESSED_BG};
use crate::sampler::bytes;
use crate::view::{Item, Line, Page, Sort};
use crate::{COLS_H, Hit, ICON, LIST_MIN, Model, NAME_MIN, PANE_W, ROW_H, procs, utf16};

/// A column after Name.
#[derive(Clone, Copy)]
pub struct Col {
    pub sort: Sort,
    pub title: &'static str,
    pub width: f32,
    /// Dropped first when the window is narrow (0 = never).
    pub drop: u8,
    /// Shaded by load, with the total above the title.
    pub heat: bool,
    pub right: bool,
}

pub const fn col(
    sort: Sort,
    title: &'static str,
    width: f32,
    drop: u8,
    heat: bool,
    right: bool,
) -> Col {
    Col {
        sort,
        title,
        width,
        drop,
        heat,
        right,
    }
}

fn columns_of(page: Page) -> Vec<Col> {
    use Sort::*;
    match page {
        Page::Processes => vec![
            col(Status, "Status", 150.0, 1, false, false),
            col(Cpu, "CPU", 78.0, 0, true, true),
            col(Memory, "Memory", 100.0, 0, true, true),
            col(Disk, "Disk", 92.0, 0, true, true),
            col(Gpu, "GPU", 74.0, 0, true, true),
            col(Publisher, "Publisher", 180.0, 2, false, false),
        ],
        Page::Users => vec![
            col(Status, "Status", 140.0, 1, false, false),
            col(Pid, "Processes", 90.0, 2, false, true),
            col(Cpu, "CPU", 78.0, 0, true, true),
            col(Memory, "Memory", 100.0, 0, true, true),
            col(Disk, "Disk", 92.0, 0, true, true),
            col(Gpu, "GPU", 74.0, 0, true, true),
        ],
        Page::Details => vec![
            col(Pid, "PID", 72.0, 0, false, true),
            col(Status, "Status", 130.0, 5, false, false),
            col(User, "User name", 140.0, 6, false, false),
            col(Cpu, "CPU", 66.0, 0, true, true),
            col(Memory, "Memory (private)", 128.0, 0, true, true),
            col(Threads, "Threads", 72.0, 2, false, true),
            col(Handles, "Handles", 80.0, 1, false, true),
            col(Gpu, "GPU", 62.0, 3, true, true),
            col(Description, "Description", 220.0, 4, false, false),
        ],
        Page::AppHistory => vec![
            col(CpuTime, "CPU time", 110.0, 0, false, true),
            col(DiskRead, "Disk read", 110.0, 0, false, true),
            col(DiskWritten, "Disk written", 116.0, 0, false, true),
            col(Pid, "Processes", 90.0, 2, false, true),
            col(Started, "Running since", 150.0, 1, false, true),
            col(Publisher, "Publisher", 180.0, 3, false, false),
        ],
        _ => Vec::new(),
    }
}

/// Background for a cell at load `f` (0..1), as Task Manager's yellow-to-orange shading.
fn heat(f: f32) -> Color {
    let f = f.clamp(0.0, 1.0);
    if f < 0.002 {
        Color::rgba(255, 196, 0, 0.035)
    } else if f < 0.6 {
        Color::rgba(255, 196, 0, 0.07 + 0.30 * f)
    } else {
        Color::rgba(255, 140, 0, 0.25 + 0.30 * f)
    }
}

/// "0%", "0.4%", "12.5%".
fn pct(v: f32) -> String {
    if v < 0.05 {
        "0%".into()
    } else {
        format!("{v:.1}%")
    }
}

/// Task Manager's memory figures: "12.4 MB", "1,240.5 MB" up to a gigabyte and a half, then GB.
pub fn mem(b: u64) -> String {
    let mb = b as f64 / 1_048_576.0;
    if mb < 1536.0 {
        let tenths = (mb * 10.0).round() as u64;
        format!("{}.{} MB", crate::chrome::fmt_int(tenths / 10), tenths % 10)
    } else {
        format!("{:.2} GB", mb / 1024.0)
    }
}

/// "0 MB/s", "0.1 MB/s".
fn disk(bps: f64) -> String {
    let mb = bps / 1_048_576.0;
    if mb < 0.05 {
        "0 MB/s".into()
    } else {
        format!("{mb:.1} MB/s")
    }
}

/// CPU time as "1:02:03" (hours, minutes, seconds) from 100 ns units.
fn cpu_time(t: u64) -> String {
    let s = t / 10_000_000;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

impl Model {
    /// The pane beside the list, when something is selected.
    pub fn pane_open(&self, size: (f32, f32)) -> bool {
        // The list comes first where there is no room for both.
        let room = self.body(size).w - PANE_W - 12.0;
        self.page.is_list() && room >= LIST_MIN && self.selected_item().is_some()
    }

    pub fn pane_rect(&self, size: (f32, f32)) -> Rect {
        let b = self.body(size);
        Rect::new(b.right() - PANE_W, b.y, PANE_W, b.h - 12.0)
    }

    /// The list area (headers and rows).
    fn list_rect(&self, size: (f32, f32)) -> Rect {
        let b = self.body(size);
        let w = if self.pane_open(size) {
            b.w - PANE_W - 12.0
        } else {
            b.w
        };
        Rect::new(b.x, b.y, w.max(0.0), b.h)
    }

    /// Where rows scroll.
    pub fn rows_rect(&self, size: (f32, f32)) -> Rect {
        let l = self.list_rect(size);
        Rect::new(l.x, l.y + COLS_H, l.w, (l.h - COLS_H).max(0.0))
    }

    pub fn max_scroll(&self, size: (f32, f32)) -> f32 {
        if self.page == Page::Sensors {
            return self.sensors_max_scroll(self.body(size));
        }
        (self.lines.len() as f32 * ROW_H - self.rows_rect(size).h).max(0.0)
    }

    pub fn visible_lines(&self, size: (f32, f32)) -> core::ops::Range<usize> {
        let t = self.rows_rect(size);
        let first = (self.scroll / ROW_H) as usize;
        let count = (t.h / ROW_H) as usize + 2;
        first.min(self.lines.len())..(first + count).min(self.lines.len())
    }

    /// Name and the columns that fit: the most droppable ones go first.
    pub fn columns(&self, size: (f32, f32)) -> (Rect, Vec<(Col, Rect)>) {
        let l = self.list_rect(size);
        let details = self.page == Page::Details && self.columns_chosen();
        let mut shown = if details {
            self.details_columns()
        } else {
            columns_of(self.page)
        };
        let mut cut = None;
        // Columns the user chose scroll sideways when they do not fit; otherwise the least
        // important ones are left out.
        while details
            && shown.len() > 1
            && l.w - shown.iter().map(|c| c.width).sum::<f32>() < NAME_MIN
        {
            cut = shown.pop();
        }
        // The first one that did not fit shows as far as there is room.
        let room = l.w - shown.iter().map(|c| c.width).sum::<f32>() - NAME_MIN;
        if let Some(mut c) = cut.filter(|c| !c.right && room >= 100.0) {
            c.width = room;
            shown.push(c);
        } else if details && let [only] = &mut shown[..] {
            only.width = only.width.min((l.w - NAME_MIN).max(100.0));
        }
        while l.w - shown.iter().map(|c| c.width).sum::<f32>() < NAME_MIN {
            let Some((i, _)) = shown
                .iter()
                .enumerate()
                .filter(|(_, c)| c.drop > 0)
                .max_by_key(|(_, c)| c.drop)
            else {
                break;
            };
            shown.remove(i);
        }
        let fixed: f32 = shown.iter().map(|c| c.width).sum();
        let mut x = l.x + (l.w - fixed).max(0.0);
        let name = Rect::new(l.x, l.y, x - l.x, COLS_H);
        let mut out = Vec::new();
        for c in shown {
            out.push((c, Rect::new(x, l.y, c.width, COLS_H)));
            x += c.width;
        }
        (name, out)
    }

    /// Detail pane controls: priority choices, then the action buttons.
    fn pane_controls(&self, size: (f32, f32)) -> Vec<(Hit, Rect)> {
        let p = self.pane_rect(size);
        let mut out = Vec::new();
        let single = self.single_pid().is_some();
        let by = p.bottom() - 16.0 - 32.0;
        if single {
            let w = (p.w - 32.0 - 4.0 * 4.0) / 5.0;
            for (i, pr) in procs::Priority::SETTABLE.iter().enumerate() {
                out.push((
                    Hit::Priority(*pr),
                    Rect::new(p.x + 16.0 + i as f32 * (w + 4.0), by - 80.0, w, 30.0),
                ));
            }
        }
        let half = (p.w - 32.0 - 8.0) / 2.0;
        out.push((Hit::OpenLocation, Rect::new(p.x + 16.0, by, half, 32.0)));
        if self.selected_item().is_some_and(Item::ends) {
            out.push((
                Hit::EndTree,
                Rect::new(p.x + 16.0 + half + 8.0, by, half, 32.0),
            ));
        }
        out
    }

    pub fn hit_list(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if self.pane_open(size) {
            if let Some((h, _)) = self
                .pane_controls(size)
                .into_iter()
                .find(|(_, r)| r.contains(x, y))
            {
                return Some(h);
            }
            if let Some((t, _, _)) = self
                .pane_tab_rects(self.pane_rect(size))
                .into_iter()
                .find(|(_, _, r)| r.contains(x, y))
            {
                return Some(Hit::PaneTab(t));
            }
            if self.pane_rect(size).contains(x, y) {
                return None;
            }
        }
        let (name, cols) = self.columns(size);
        if name.contains(x, y) {
            return Some(Hit::Column(Sort::Name));
        }
        if let Some((c, _)) = cols.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Column(c.sort));
        }
        let t = self.rows_rect(size);
        if t.contains(x, y) {
            let i = ((y - t.y + self.scroll) / ROW_H) as usize;
            if let Some(Line::Item(it)) = self.lines.get(i) {
                let indent = it.depth.min(12) as f32 * 20.0;
                if it.expandable && x < t.x + indent + 24.0 && x >= t.x + indent {
                    return Some(Hit::Chevron(i));
                }
                return Some(Hit::Row(i));
            }
        }
        None
    }

    /// Totals above the load columns.
    fn total(&self, sort: Sort) -> Option<(String, f32)> {
        let s = &self.sampler;
        match sort {
            Sort::Cpu => Some((format!("{:.0}%", s.cpu), s.cpu / 100.0)),
            Sort::Memory => s.memory.map(|m| {
                let f = m.total.saturating_sub(m.available) as f32 / m.total.max(1) as f32;
                (format!("{:.0}%", f * 100.0), f)
            }),
            Sort::Disk => self
                .perf
                .last
                .disk_active
                .map(|a| (format!("{a:.0}%"), a as f32 / 100.0)),
            Sort::Gpu => self
                .perf
                .last
                .gpu
                .map(|g| (format!("{:.0}%", g.max(0.0)), g as f32 / 100.0)),
            _ => None,
        }
    }

    pub fn draw_list(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let st = &self.st;
        let (name, cols) = self.columns(size);
        // Headers: a sorted column shows its arrow; load columns show their total above.
        let arrow = |s: Sort| match (self.sort == s, self.descending) {
            (true, true) => "\u{E70D}",
            (true, false) => "\u{E70E}",
            _ => "",
        };
        if self.hover == Some(Hit::Column(Sort::Name)) {
            c.fill_rect(name, HOVER);
        }
        c.text(
            &utf16("Name"),
            &st.col,
            Rect::new(name.x + 12.0, name.y + 24.0, name.w - 24.0, 22.0),
            MUTED,
        );
        if !arrow(Sort::Name).is_empty() {
            c.text(
                &utf16(arrow(Sort::Name)),
                &st.glyph_small,
                Rect::new(name.x + name.w / 2.0 - 8.0, name.y + 2.0, 16.0, 14.0),
                MUTED,
            );
        }
        for (col, r) in &cols {
            if self.hover == Some(Hit::Column(col.sort)) {
                c.fill_rect(*r, HOVER);
            }
            c.fill_rect(Rect::new(r.x, r.y + 8.0, 1.0, r.h - 12.0), LAYER_BORDER);
            let inner = Rect::new(r.x + 8.0, r.y, r.w - 16.0, r.h);
            if !arrow(col.sort).is_empty() {
                c.text(
                    &utf16(arrow(col.sort)),
                    &st.glyph_small,
                    Rect::new(r.x + r.w / 2.0 - 8.0, r.y + 2.0, 16.0, 14.0),
                    MUTED,
                );
            }
            if col.heat
                && let Some((t, f)) = self.total(col.sort)
            {
                c.text(
                    &utf16(&t),
                    &st.total,
                    Rect::new(inner.x, inner.y + 6.0, inner.w, 22.0),
                    if f > 0.8 {
                        Color::rgba(255, 160, 60, 1.0)
                    } else {
                        TEXT
                    },
                );
            }
            c.text(
                &utf16(col.title),
                if col.right { &st.col_r } else { &st.col },
                Rect::new(inner.x, inner.y + 24.0, inner.w, 22.0),
                MUTED,
            );
        }
        let t = self.rows_rect(size);
        c.fill_rect(Rect::new(t.x, t.y - 1.0, t.w, 1.0), LAYER_BORDER);
        c.clip(t, |c| self.draw_rows(c, size, &name, &cols));
        if self.lines.is_empty() {
            let msg = if self.query.trim().is_empty() {
                "Reading processes…".to_string()
            } else {
                format!("No results for \u{201C}{}\u{201D}", self.query.trim())
            };
            c.text(
                &utf16(&msg),
                &st.cell,
                Rect::new(t.x + 12.0, t.y + 8.0, t.w - 24.0, ROW_H),
                MUTED,
            );
        }
        if self.pane_open(size) {
            self.draw_pane(c, size);
        }
    }

    fn draw_rows(&self, c: &mut Canvas<'_>, size: (f32, f32), name: &Rect, cols: &[(Col, Rect)]) {
        let st = &self.st;
        let t = self.rows_rect(size);
        let total_mem = self.sampler.memory.map_or(1, |m| m.total.max(1)) as f32;
        for k in self.visible_lines(size) {
            let y = t.y + k as f32 * ROW_H - self.scroll;
            let rr = Rect::new(t.x, y, t.w, ROW_H);
            let item = match &self.lines[k] {
                Line::Header(title) => {
                    c.text(
                        &utf16(title),
                        &st.section,
                        Rect::new(rr.x + 12.0, y + 4.0, name.w - 24.0, ROW_H - 4.0),
                        TEXT,
                    );
                    continue;
                }
                Line::Item(i) => i,
            };
            // Load shading first, then the selection or hover over the whole row.
            for (col, r) in cols {
                if !col.heat {
                    continue;
                }
                let f = match col.sort {
                    Sort::Cpu => item.cpu.map(|v| v / 30.0),
                    Sort::Memory => item.private.map(|b| b as f32 / total_mem * 8.0),
                    Sort::Disk => item.io_rate.map(|b| (b / 20_971_520.0) as f32),
                    Sort::Gpu => item.gpu.map(|g| g / 40.0),
                    _ => None,
                };
                c.fill_rect(Rect::new(r.x, y, r.w, ROW_H), heat(f.unwrap_or(0.0)));
            }
            if self.selected.as_ref() == Some(&item.key) {
                c.fill_rect(rr, SELECTED);
                c.fill_round_rect(
                    Rect::new(rr.x + 1.0, y + 8.0, 3.0, ROW_H - 16.0),
                    1.5,
                    ACCENT,
                );
            } else if self.hover == Some(Hit::Row(k)) || self.hover == Some(Hit::Chevron(k)) {
                c.fill_rect(rr, HOVER);
            }
            let indent = item.depth.min(12) as f32 * 20.0;
            if item.expandable {
                let cr = Rect::new(rr.x + indent + 4.0, y, 20.0, ROW_H);
                if self.hover == Some(Hit::Chevron(k)) {
                    c.fill_round_rect(cr.inset(0.0, 6.0), 4.0, HOVER);
                }
                c.text(
                    &utf16(if item.expanded {
                        "\u{E70D}"
                    } else {
                        "\u{E76C}"
                    }),
                    &st.glyph_small,
                    cr,
                    MUTED,
                );
            }
            let ir = Rect::new(rr.x + indent + 28.0, y + (ROW_H - ICON) / 2.0, ICON, ICON);
            if item.key.starts_with("user:") {
                c.text(&utf16("\u{E77B}"), &st.glyph, ir.inset(-4.0, -4.0), TEXT);
            } else {
                match self.icon_for(item) {
                    Some(img) => c.image(img, ir, 1.0),
                    None => c.text(&utf16("\u{E7C4}"), &st.glyph, ir.inset(-4.0, -4.0), MUTED),
                }
            }
            let mut label = item.name.clone();
            if item.expandable && self.page == Page::Processes {
                label.push_str(&format!(" ({})", item.pids.len()));
            }
            c.text(
                &utf16(&label),
                &st.cell,
                Rect::new(
                    ir.right() + 10.0,
                    y,
                    (name.right() - ir.right() - 18.0).max(0.0),
                    ROW_H,
                ),
                TEXT,
            );
            for (col, r) in cols {
                let (text, color) = self.cell(item, col.sort);
                if text.is_empty() {
                    continue;
                }
                c.text(
                    &utf16(&text),
                    if col.right { &st.cell_r } else { &st.cell },
                    Rect::new(r.x + 8.0, y, r.w - 16.0, ROW_H),
                    color,
                );
            }
        }
    }

    /// The text and color of one cell.
    fn cell(&self, item: &Item, sort: Sort) -> (String, Color) {
        let denied = || ("denied".to_string(), FAINT);
        match sort {
            Sort::Name => (String::new(), TEXT),
            Sort::Pid => match self.page {
                Page::Details => (item.pids[0].to_string(), TEXT),
                _ => (item.pids.len().to_string(), TEXT),
            },
            Sort::Status => {
                let color = if item.hung {
                    RED
                } else if item.status.starts_with("Efficiency") {
                    GREEN
                } else {
                    MUTED
                };
                let text = if item.status.is_empty() && self.page == Page::Details {
                    "Running".to_string()
                } else {
                    item.status.clone()
                };
                (text, color)
            }
            Sort::Cpu => item.cpu.map_or_else(denied, |v| (pct(v), TEXT)),
            Sort::Memory => item.private.map_or_else(denied, |b| (mem(b), TEXT)),
            Sort::Disk => item.io_rate.map_or_else(denied, |r| (disk(r), TEXT)),
            Sort::Gpu => item.gpu.map_or(("n/a".into(), FAINT), |g| (pct(g), TEXT)),
            Sort::Threads => (item.threads.to_string(), TEXT),
            Sort::Handles => item.handles.map_or_else(denied, |h| (h.to_string(), TEXT)),
            Sort::Publisher => (item.publisher.clone().unwrap_or_default(), MUTED),
            Sort::User => match &item.user {
                Some(u) => (u.rsplit('\\').next().unwrap_or(u).to_string(), TEXT),
                None => ("not readable".into(), FAINT),
            },
            Sort::Description => (item.description.clone(), MUTED),
            Sort::CpuTime => item.cpu_time.map_or_else(denied, |t| (cpu_time(t), TEXT)),
            Sort::DiskRead => item.io_total.map_or_else(denied, |t| (bytes(t.0), TEXT)),
            Sort::DiskWritten => item.io_total.map_or_else(denied, |t| (bytes(t.1), TEXT)),
            Sort::Started => (started_text(item.started), MUTED),
            Sort::Extra(e) => self.extra_cell(item, e),
        }
    }

    fn draw_pane(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let Some(item) = self.selected_item() else {
            return;
        };
        let st = &self.st;
        let p = self.pane_rect(size);
        c.fill_round_rect(p, 8.0, FIELD);
        c.stroke_round_rect(p.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);
        // Icon, name, path.
        let ir = Rect::new(p.x + 16.0, p.y + 16.0, 32.0, 32.0);
        let large = item
            .icon_path
            .as_ref()
            .and_then(|p| self.icons.get(&format!("{}|large", p.to_lowercase())))
            .and_then(|o| o.as_ref());
        match (item.key.starts_with("user:"), large) {
            (true, _) => c.text(&utf16("\u{E77B}"), &st.glyph_nav, ir, TEXT),
            (false, Some(img)) => c.image(img, ir, 1.0),
            (false, None) => c.text(&utf16("\u{E7C4}"), &st.glyph_nav, ir, MUTED),
        }
        let tx = ir.right() + 12.0;
        let tw = p.right() - tx - 16.0;
        c.text(
            &utf16(&item.name),
            &st.pane_title,
            Rect::new(tx, ir.y - 3.0, tw, 22.0),
            TEXT,
        );
        let sub = if item.key.starts_with("user:") {
            item.user.clone().unwrap_or_default()
        } else {
            item.icon_path
                .clone()
                .unwrap_or_else(|| "path not readable".into())
        };
        c.text(
            &utf16(&sub),
            &st.small,
            Rect::new(tx, ir.y + 18.0, tw, 18.0),
            MUTED,
        );

        let row = self
            .sampler
            .rows
            .iter()
            .find(|r| Some(&r.pid) == item.pids.first());
        let single = self.single_pid().is_some();
        let na = |o: Option<String>| o.unwrap_or_else(|| "denied".into());
        let mut facts: Vec<(&str, String)> = Vec::new();
        if single && let Some(r) = row {
            facts.push(("PID", format!("{} (parent {})", r.pid, r.parent)));
            if let Some((pid, user)) = &self.selected_user
                && *pid == r.pid
            {
                facts.push((
                    "User",
                    user.clone().unwrap_or_else(|| "not readable".into()),
                ));
            }
            facts.push(("Started", started_text(r.created)));
            facts.push((
                "Priority",
                r.priority
                    .map_or("not readable".into(), |p| p.label().to_string()),
            ));
        } else {
            facts.push(("Processes", item.pids.len().to_string()));
        }
        if let Some(p) = &item.publisher {
            facts.push(("Publisher", p.clone()));
        }
        if !item.status.is_empty() {
            facts.push(("Status", item.status.clone()));
        }
        facts.push(("CPU", na(item.cpu.map(pct))));
        facts.push(("CPU time", na(item.cpu_time.map(cpu_time))));
        facts.push(("Memory (private)", na(item.private.map(mem))));
        if let (true, Some(r)) = (single, row) {
            facts.push((
                "Working set / peak",
                na(r.working_set
                    .zip(r.peak_working_set)
                    .map(|(w, p)| format!("{} / {}", mem(w), mem(p)))),
            ));
        }
        facts.push((
            "Disk read / written",
            na(item
                .io_total
                .map(|(rd, wr)| format!("{} / {}", bytes(rd), bytes(wr)))),
        ));
        facts.push(("Disk now", na(item.io_rate.map(disk))));
        facts.push(("GPU", na(item.gpu.map(pct))));
        let count = |n: u32| crate::chrome::fmt_int(u64::from(n));
        facts.push(("Threads", count(item.threads)));
        facts.push(("Handles", na(item.handles.map(count))));
        let controls = self.pane_controls(size);
        let facts_end = controls
            .first()
            .map_or(p.bottom(), |(_, r)| r.y - if single { 30.0 } else { 12.0 });
        let tabs = self.pane_tab_rects(p);
        let list_top = tabs.first().map_or(ir.bottom(), |(_, _, r)| r.bottom()) + 10.0;
        self.draw_pane_tabs(
            c,
            p,
            Rect::new(
                p.x + 16.0,
                list_top,
                p.w - 32.0,
                (facts_end - list_top).max(0.0),
            ),
        );
        if !tabs.is_empty() && self.pane.tab != crate::pane_tabs::Tab::Overview {
            facts.clear();
        }
        let mut y = if tabs.is_empty() {
            ir.bottom() + 16.0
        } else {
            list_top
        };
        for (k, v) in facts {
            if y + 22.0 > facts_end {
                break;
            }
            c.text(
                &utf16(k),
                &st.small,
                Rect::new(p.x + 16.0, y, 128.0, 22.0),
                MUTED,
            );
            c.text(
                &utf16(&v),
                &st.small,
                Rect::new(p.x + 144.0, y, p.w - 160.0, 22.0),
                TEXT,
            );
            y += 22.0;
        }

        // Controls.
        let current = row.and_then(|r| r.priority);
        for (hit, r) in &controls {
            let hover = self.hover == Some(*hit);
            match *hit {
                Hit::Priority(pr) => {
                    let on = current == Some(pr);
                    c.fill_round_rect(
                        *r,
                        5.0,
                        if on {
                            ACCENT
                        } else if hover {
                            PRESSED_BG
                        } else {
                            HOVER
                        },
                    );
                    let label = match pr {
                        procs::Priority::Idle => "Low",
                        procs::Priority::BelowNormal => "Below",
                        procs::Priority::Normal => "Normal",
                        procs::Priority::AboveNormal => "Above",
                        procs::Priority::High => "High",
                        procs::Priority::Other => "RT",
                    };
                    c.text(
                        &utf16(label),
                        &st.small_button,
                        *r,
                        if on { TEXT } else { MUTED },
                    );
                }
                Hit::OpenLocation => {
                    c.fill_round_rect(*r, 5.0, if hover { PRESSED_BG } else { HOVER });
                    c.text(
                        &utf16("Open file location"),
                        &st.small_button,
                        *r,
                        if item.icon_path.is_some() {
                            TEXT
                        } else {
                            FAINT
                        },
                    );
                }
                Hit::EndTree => {
                    let armed = self.end_armed.as_ref() == Some(&item.key) && self.end_tree;
                    let bg = if armed {
                        RED
                    } else if hover {
                        RED.with_alpha(0.75)
                    } else {
                        RED.with_alpha(0.5)
                    };
                    c.fill_round_rect(*r, 5.0, bg);
                    c.text(
                        &utf16(if armed {
                            "Click to confirm"
                        } else {
                            "End process tree"
                        }),
                        &st.small_button,
                        *r,
                        TEXT,
                    );
                }
                _ => {}
            }
        }
        if single && let Some((_, r)) = controls.first() {
            c.text(
                &utf16("Priority"),
                &st.small,
                Rect::new(r.x, r.y - 24.0, 120.0, 20.0),
                MUTED,
            );
        }
    }
}

/// A creation time as a short date and time, "unknown" when 0.
fn started_text(created: u64) -> String {
    crow_win32::clock::from_file_time(created)
        .map(|t| {
            let mut s = String::from_utf16_lossy(&t.date_short());
            s.push_str("  ");
            s.push_str(&String::from_utf16_lossy(&t.time_short()));
            s
        })
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_task_manager() {
        assert_eq!(pct(0.0), "0%");
        assert_eq!(pct(0.42), "0.4%");
        assert_eq!(mem(12 * 1_048_576 + 419_430), "12.4 MB");
        assert_eq!(mem(3 * 1_073_741_824), "3.00 GB");
        assert_eq!(disk(1000.0), "0 MB/s");
        assert_eq!(disk(1_572_864.0), "1.5 MB/s");
        assert_eq!(cpu_time(36_610_000_000), "1:01:01");
    }

    #[test]
    fn every_list_page_has_columns() {
        for p in [
            Page::Processes,
            Page::Users,
            Page::Details,
            Page::AppHistory,
        ] {
            assert!(!columns_of(p).is_empty());
        }
    }
}
