//! CrowShell Tasks: what is running and how loaded the system is (spec §7, Task Manager
//! replacement, standalone for now).
//!
//! A native window (Mica backdrop, dark mode, Direct2D in software) with summary cards for CPU
//! (with a minute of history), memory, processes and up time, and a sortable, searchable process
//! list with icons, CPU and private memory. Processes that refuse a limited query show "access
//! denied", never zero. End task needs a second click to confirm.
//!
//! Sampling runs once a second only while the window is visible: minimized or closed, the app
//! costs nothing (spec §2: on-demand tools, zero idle cost when closed).
//!
//! ```text
//! crowshell-tasks                    # open the window
//! crowshell-tasks --snapshot out.png # render the window offscreen to a PNG and exit
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod sampler;

use std::collections::HashMap;
use std::process::ExitCode;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Rect, Renderer, Surface, TextStyle,
};
use crow_win32::dwm::{self, Backdrop};
use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi};

use sampler::{Sampler, bytes, uptime};

const CLASS: &str = "CrowShell.Tasks";
const TIMER_SAMPLE: usize = 1;
const TIMER_DISARM: usize = 2;
const SAMPLE_MS: u32 = 1000;

// Lucent tokens (kept in step with apps/shell/src/theme.rs until a shared theme crate exists).
const FONT: &str = "Segoe UI Variable Text";
const FONT_DISPLAY: &str = "Segoe UI Variable Display";
const FONT_ICONS: &str = "Segoe Fluent Icons";
const TEXT: Color = Color::rgba(245, 245, 247, 1.0);
const MUTED: Color = Color::rgba(235, 235, 245, 0.62);
const FAINT: Color = Color::rgba(235, 235, 245, 0.34);
const CARD: Color = Color::rgba(255, 255, 255, 0.06);
const CARD_HOVER: Color = Color::rgba(255, 255, 255, 0.10);
const SELECTED: Color = Color::rgba(10, 132, 255, 0.28);
const BORDER: Color = Color::rgba(255, 255, 255, 0.10);
const ACCENT: Color = Color::rgba(10, 132, 255, 1.0);
const GREEN: Color = Color::rgba(48, 209, 88, 1.0);
const RED: Color = Color::rgba(255, 69, 58, 1.0);
const BASE_OPAQUE: Color = Color::rgba(28, 28, 32, 1.0);
const BASE_MICA: Color = Color::rgba(20, 20, 24, 0.35);

// Layout, DIPs.
const M: f32 = 20.0;
const HEADER_Y: f32 = 14.0;
const HEADER_H: f32 = 40.0;
const CARDS_Y: f32 = 66.0;
const CARDS_H: f32 = 88.0;
const TABLE_Y: f32 = CARDS_Y + CARDS_H + 16.0;
const COLS_H: f32 = 32.0;
const ROW_H: f32 = 34.0;
const FOOTER_H: f32 = 58.0;
const COL_PID: f32 = 84.0;
const COL_CPU: f32 = 84.0;
const COL_MEM: f32 = 116.0;
const ICON: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sort {
    Name,
    Pid,
    Cpu,
    Memory,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Column(Sort),
    Row(usize),
    EndTask,
}

struct Styles {
    title: TextStyle,
    search: TextStyle,
    card_label: TextStyle,
    card_value: TextStyle,
    card_sub: TextStyle,
    col: TextStyle,
    col_r: TextStyle,
    cell: TextStyle,
    cell_r: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
    footer: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Model {
    renderer: Renderer,
    st: Styles,
    sampler: Sampler,
    /// Icons by lowercase executable path; pid -> path is cached while the pid lives.
    icons: HashMap<String, Option<Image>>,
    paths: HashMap<u32, Option<String>>,
    icon_px: u32,
    query: String,
    sort: Sort,
    descending: bool,
    view: Vec<usize>,
    selected: Option<u32>,
    hover: Option<Hit>,
    scroll: f32,
    end_armed: Option<u32>,
    status: Option<String>,
    opaque: bool,
}

impl Model {
    fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            title: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
            search: r.text_style(FONT, 13.0, N, Align::Leading)?,
            card_label: r.text_style(FONT, 11.0, N, Align::Leading)?,
            card_value: r.text_style(FONT_DISPLAY, 21.0, S, Align::Leading)?,
            card_sub: r.text_style(FONT, 11.0, N, Align::Leading)?,
            col: r.text_style(FONT, 11.5, S, Align::Leading)?,
            col_r: r.text_style(FONT, 11.5, S, Align::Trailing)?,
            cell: r.text_style(FONT, 12.5, N, Align::Leading)?,
            cell_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
            glyph: r.text_style(FONT_ICONS, 13.0, N, Align::Center)?,
            button: r.text_style(FONT, 12.5, S, Align::Center)?,
            footer: r.text_style(FONT, 12.0, N, Align::Leading)?,
        };
        Ok(Self {
            renderer: r,
            st,
            sampler: Sampler::new(),
            icons: HashMap::new(),
            paths: HashMap::new(),
            icon_px: 0,
            query: String::new(),
            sort: Sort::Cpu,
            descending: true,
            view: Vec::new(),
            selected: None,
            hover: None,
            scroll: 0.0,
            end_armed: None,
            status: None,
            opaque: false,
        })
    }

    fn sample(&mut self) {
        self.sampler.sample();
        let live: std::collections::HashSet<u32> =
            self.sampler.rows.iter().map(|r| r.pid).collect();
        self.paths.retain(|p, _| live.contains(p));
        if self.selected.is_some_and(|p| !live.contains(&p)) {
            self.selected = None;
        }
        self.refresh_view();
    }

    fn refresh_view(&mut self) {
        let q = self.query.trim().to_lowercase();
        let rows = &self.sampler.rows;
        let mut v: Vec<usize> = (0..rows.len())
            .filter(|&i| {
                q.is_empty() || rows[i].name_lower.contains(&q) || rows[i].pid.to_string() == q
            })
            .collect();
        let key_cmp = |a: &usize, b: &usize| {
            let (ra, rb) = (&rows[*a], &rows[*b]);
            let o = match self.sort {
                Sort::Name => ra.name_lower.cmp(&rb.name_lower),
                Sort::Pid => ra.pid.cmp(&rb.pid),
                Sort::Cpu => ra
                    .cpu
                    .unwrap_or(-1.0)
                    .partial_cmp(&rb.cpu.unwrap_or(-1.0))
                    .unwrap_or(core::cmp::Ordering::Equal),
                Sort::Memory => ra.private.unwrap_or(0).cmp(&rb.private.unwrap_or(0)),
            };
            let o = if self.descending { o.reverse() } else { o };
            o.then_with(|| ra.name_lower.cmp(&rb.name_lower))
        };
        v.sort_by(key_cmp);
        self.view = v;
    }

    fn table(&self, size: (f32, f32)) -> Rect {
        Rect::new(
            M,
            TABLE_Y + COLS_H,
            size.0 - 2.0 * M,
            (size.1 - TABLE_Y - COLS_H - FOOTER_H).max(0.0),
        )
    }

    fn max_scroll(&self, size: (f32, f32)) -> f32 {
        (self.view.len() as f32 * ROW_H - self.table(size).h).max(0.0)
    }

    fn columns(&self, size: (f32, f32)) -> [(Sort, Rect); 4] {
        let w = size.0 - 2.0 * M;
        let x_mem = M + w - COL_MEM;
        let x_cpu = x_mem - COL_CPU;
        let x_pid = x_cpu - COL_PID;
        [
            (Sort::Name, Rect::new(M, TABLE_Y, x_pid - M, COLS_H)),
            (Sort::Pid, Rect::new(x_pid, TABLE_Y, COL_PID, COLS_H)),
            (Sort::Cpu, Rect::new(x_cpu, TABLE_Y, COL_CPU, COLS_H)),
            (Sort::Memory, Rect::new(x_mem, TABLE_Y, COL_MEM, COLS_H)),
        ]
    }

    fn end_button(&self, size: (f32, f32)) -> Rect {
        let w = if self.end_armed.is_some() {
            150.0
        } else {
            110.0
        };
        Rect::new(size.0 - M - w, size.1 - FOOTER_H + 12.0, w, 34.0)
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if self.end_button(size).contains(x, y) {
            return Some(Hit::EndTask);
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

    /// Loads icons for the rows that are about to be drawn.
    fn ensure_icons(&mut self, size: (f32, f32), d: u32) {
        let px = dpi::to_px(ICON, d).max(16) as u32;
        if px != self.icon_px {
            self.icons.clear();
            self.icon_px = px;
        }
        let t = self.table(size);
        let first = (self.scroll / ROW_H) as usize;
        let count = (t.h / ROW_H) as usize + 2;
        let pids: Vec<u32> = self
            .view
            .iter()
            .skip(first)
            .take(count)
            .map(|&i| self.sampler.rows[i].pid)
            .collect();
        for pid in pids {
            let path = self
                .paths
                .entry(pid)
                .or_insert_with(|| crow_win32::process::image_path(pid).ok())
                .clone();
            if let Some(p) = path {
                let key = p.to_lowercase();
                if !self.icons.contains_key(&key) {
                    let img = crow_win32::icon::file_icon_sized(&p, px)
                        .and_then(|i| self.renderer.image_from_icon(&i).ok());
                    self.icons.insert(key, img);
                }
            }
        }
    }

    fn icon_for(&self, pid: u32) -> Option<&Image> {
        let p = self.paths.get(&pid)?.as_ref()?;
        self.icons.get(&p.to_lowercase())?.as_ref()
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let size = c.size();
        let (w, h) = size;
        c.clear(Color::TRANSPARENT);
        c.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            if self.opaque { BASE_OPAQUE } else { BASE_MICA },
        );

        // Header: title and search.
        c.text(
            &utf16("Tasks"),
            &self.st.title,
            Rect::new(M, HEADER_Y, 200.0, HEADER_H),
            TEXT,
        );
        let sf = Rect::new(w - M - 280.0, HEADER_Y + 2.0, 280.0, 36.0);
        c.fill_round_rect(sf, 10.0, CARD);
        c.stroke_round_rect(sf.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        c.stroke_ellipse(sf.x + 18.0, sf.y + 17.0, 5.5, 5.5, MUTED, 1.5);
        c.line(
            (sf.x + 22.0, sf.y + 21.0),
            (sf.x + 25.5, sf.y + 24.5),
            MUTED,
            1.6,
        );
        let tr = Rect::new(sf.x + 34.0, sf.y, sf.w - 44.0, sf.h);
        if self.query.is_empty() {
            c.text(&utf16("Search by name or PID"), &self.st.search, tr, FAINT);
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.st.search, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.st.search).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, sf.y + 10.0, 1.5, 16.0), ACCENT);
        }

        // Summary cards.
        let gap = 12.0;
        let cw = (w - 2.0 * M - 3.0 * gap) / 4.0;
        let card = |i: usize| Rect::new(M + i as f32 * (cw + gap), CARDS_Y, cw, CARDS_H);
        let s = &self.sampler;
        for i in 0..4 {
            c.fill_round_rect(card(i), 14.0, CARD);
        }
        let label = |c: &mut Canvas<'_>, r: Rect, t: &str| {
            c.text(
                &utf16(t),
                &self.st.card_label,
                Rect::new(r.x + 14.0, r.y + 10.0, r.w - 28.0, 16.0),
                MUTED,
            )
        };
        let value = |c: &mut Canvas<'_>, r: Rect, t: &str| {
            c.text(
                &utf16(t),
                &self.st.card_value,
                Rect::new(r.x + 14.0, r.y + 28.0, r.w - 28.0, 30.0),
                TEXT,
            )
        };
        let sub = |c: &mut Canvas<'_>, r: Rect, t: &str| {
            c.text(
                &utf16(t),
                &self.st.card_sub,
                Rect::new(r.x + 14.0, r.y + 60.0, r.w - 28.0, 16.0),
                MUTED,
            )
        };
        // CPU with sparkline.
        let r = card(0);
        label(c, r, "CPU");
        value(c, r, &format!("{:.0}%", s.cpu));
        sub(
            c,
            r,
            &format!(
                "{} logical processors",
                crow_win32::procs::processor_count()
            ),
        );
        let g = Rect::new(r.x + r.w * 0.48, r.y + 16.0, r.w * 0.52 - 14.0, r.h - 32.0);
        c.fill_rect(Rect::new(g.x, g.bottom(), g.w, 1.0), BORDER);
        let n = s.history.len();
        if n >= 2 {
            let step = g.w / (sampler::HISTORY - 1) as f32;
            let x0 = g.right() - (n - 1) as f32 * step;
            let pt = |k: usize, v: f32| {
                (
                    x0 + k as f32 * step,
                    g.bottom() - g.h * (v / 100.0).clamp(0.0, 1.0),
                )
            };
            for (k, (a, b)) in s.history.iter().zip(s.history.iter().skip(1)).enumerate() {
                c.line(pt(k, *a), pt(k + 1, *b), ACCENT, 1.6);
            }
        }
        // Memory with bar.
        let r = card(1);
        label(c, r, "Memory");
        match s.memory {
            Some(m) => {
                let used = m.total.saturating_sub(m.available);
                value(c, r, &format!("{} / {}", bytes(used), bytes(m.total)));
                let f = used as f32 / m.total.max(1) as f32;
                let bar = Rect::new(r.x + 14.0, r.y + 66.0, r.w - 28.0, 6.0);
                c.fill_round_rect(bar, 3.0, BORDER);
                c.fill_round_rect(
                    Rect::new(bar.x, bar.y, bar.w * f, bar.h),
                    3.0,
                    if f > 0.85 { RED } else { GREEN },
                );
            }
            None => value(c, r, "unavailable"),
        }
        // Processes.
        let r = card(2);
        label(c, r, "Processes");
        value(c, r, &format!("{}", s.rows.len()));
        sub(
            c,
            r,
            &format!("{} threads · {} not readable", s.threads, s.denied),
        );
        // Up time.
        let r = card(3);
        label(c, r, "Up time");
        value(c, r, &uptime(crow_win32::procs::uptime_ms()));
        sub(c, r, "since the last restart");

        // Column headers.
        for (sort, r) in self.columns(size) {
            if self.hover == Some(Hit::Column(sort)) {
                c.fill_round_rect(r.inset(0.0, 2.0), 8.0, CARD);
            }
            let name = match sort {
                Sort::Name => "Name",
                Sort::Pid => "PID",
                Sort::Cpu => "CPU",
                Sort::Memory => "Memory",
            };
            let arrow = if self.sort == sort {
                if self.descending {
                    " \u{2193}"
                } else {
                    " \u{2191}"
                }
            } else {
                ""
            };
            let t = utf16(&format!("{name}{arrow}"));
            let color = if self.sort == sort { TEXT } else { MUTED };
            match sort {
                Sort::Name => c.text(
                    &t,
                    &self.st.col,
                    Rect::new(r.x + 12.0, r.y, r.w - 12.0, r.h),
                    color,
                ),
                _ => c.text(
                    &t,
                    &self.st.col_r,
                    Rect::new(r.x, r.y, r.w - 12.0, r.h),
                    color,
                ),
            }
        }
        let t = self.table(size);
        c.fill_rect(Rect::new(t.x, t.y - 1.0, t.w, 1.0), BORDER);

        // Rows (virtualized, clipped to the table).
        c.clip(t, |c| self.draw_rows(c, size));

        self.draw_footer(c, size);
    }

    fn draw_rows(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let s = &self.sampler;
        let t = self.table(size);
        let cols = self.columns(size);
        let first = (self.scroll / ROW_H) as usize;
        let count = (t.h / ROW_H) as usize + 2;
        for (k, &ri) in self.view.iter().enumerate().skip(first).take(count) {
            let y = t.y + k as f32 * ROW_H - self.scroll;
            if y + ROW_H <= t.y || y >= t.bottom() {
                continue;
            }
            let row = &s.rows[ri];
            let rr = Rect::new(t.x, y, t.w, ROW_H);
            if self.selected == Some(row.pid) {
                c.fill_round_rect(rr.inset(0.0, 1.0), 8.0, SELECTED);
            } else if self.hover == Some(Hit::Row(k)) {
                c.fill_round_rect(rr.inset(0.0, 1.0), 8.0, CARD_HOVER);
            }
            let ir = Rect::new(rr.x + 12.0, y + (ROW_H - ICON) / 2.0, ICON, ICON);
            match self.icon_for(row.pid) {
                Some(img) => c.image(img, ir, 1.0),
                None => {
                    c.fill_round_rect(ir, 5.0, CARD_HOVER);
                    c.text(&utf16("\u{E7C4}"), &self.st.glyph, ir, MUTED);
                }
            }
            let name_r = Rect::new(ir.right() + 10.0, y, cols[1].1.x - ir.right() - 18.0, ROW_H);
            c.text(&row.name, &self.st.cell, name_r, TEXT);
            let cell = |c: &mut Canvas<'_>, col: Rect, t: &str, color: Color| {
                c.text(
                    &utf16(t),
                    &self.st.cell_r,
                    Rect::new(col.x, y, col.w - 12.0, ROW_H),
                    color,
                )
            };
            cell(c, cols[1].1, &row.pid.to_string(), MUTED);
            match row.cpu {
                Some(v) => cell(
                    c,
                    cols[2].1,
                    &format!("{v:.1}%"),
                    if v >= 10.0 { TEXT } else { MUTED },
                ),
                None => cell(c, cols[2].1, "denied", FAINT),
            }
            match row.private {
                Some(b) => cell(c, cols[3].1, &bytes(b), MUTED),
                None => cell(c, cols[3].1, "denied", FAINT),
            }
        }
    }

    fn draw_footer(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let s = &self.sampler;
        let fy = h - FOOTER_H;
        c.fill_rect(Rect::new(M, fy, w - 2.0 * M, 1.0), BORDER);
        let sel = self
            .selected
            .and_then(|p| s.rows.iter().find(|r| r.pid == p))
            .map(|r| format!("{} (PID {})", String::from_utf16_lossy(&r.name), r.pid));
        let status = self.status.clone().unwrap_or_else(|| match &sel {
            Some(s) => format!("Selected: {s}"),
            None => format!(
                "{} shown · click a column to sort · type to search",
                self.view.len()
            ),
        });
        c.text(
            &utf16(&status),
            &self.st.footer,
            Rect::new(M + 4.0, fy, w - 2.0 * M - 180.0, FOOTER_H),
            MUTED,
        );
        let b = self.end_button(size);
        let enabled = self.selected.is_some();
        let (bg, label) = match (self.end_armed.is_some(), enabled) {
            (true, _) => (RED, "Confirm end task"),
            (false, true) => (
                if self.hover == Some(Hit::EndTask) {
                    RED.with_alpha(0.85)
                } else {
                    RED.with_alpha(0.65)
                },
                "End task",
            ),
            (false, false) => (CARD, "End task"),
        };
        c.fill_round_rect(b, 10.0, bg);
        c.text(
            &utf16(label),
            &self.st.button,
            b,
            if enabled { TEXT } else { FAINT },
        );
    }
}

struct App {
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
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
        let cur = m
            .selected
            .and_then(|p| m.view.iter().position(|&i| m.sampler.rows[i].pid == p));
        let next = match cur {
            Some(c) => (c as isize + delta).clamp(0, m.view.len() as isize - 1) as usize,
            None => 0,
        };
        m.selected = Some(m.sampler.rows[m.view[next]].pid);
        let t = m.table(Self::size(win));
        let top = next as f32 * ROW_H;
        if top < m.scroll {
            m.scroll = top;
        } else if top + ROW_H > m.scroll + t.h {
            m.scroll = top + ROW_H - t.h;
        }
        m.end_armed = None;
        win.invalidate();
    }

    fn end_task(&mut self, win: Win) {
        let Some(pid) = self.model.selected else {
            return;
        };
        if self.model.end_armed != Some(pid) {
            self.model.end_armed = Some(pid);
            win.set_timer(TIMER_DISARM, 4000);
            win.invalidate();
            return;
        }
        win.kill_timer(TIMER_DISARM);
        self.model.end_armed = None;
        self.model.status = Some(match crow_win32::procs::terminate(pid) {
            Ok(()) => format!("Ended PID {pid}"),
            Err(e) => format!("Could not end PID {pid}: {}", e.message()),
        });
        self.model.sample();
        win.invalidate();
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
                self.model.sample();
                win.set_timer(TIMER_SAMPLE, SAMPLE_MS);
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_SIZE => {
                // Sample only while visible: minimized costs nothing.
                if m.wparam == 1 {
                    win.kill_timer(TIMER_SAMPLE);
                } else {
                    win.set_timer(TIMER_SAMPLE, SAMPLE_MS);
                }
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
            WM_TIMER if m.wparam == TIMER_SAMPLE => {
                self.model.sample();
                let max = self.model.max_scroll(Self::size(win));
                self.model.scroll = self.model.scroll.min(max);
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_DISARM => {
                win.kill_timer(TIMER_DISARM);
                self.model.end_armed = None;
                win.invalidate();
                Some(0)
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
                match self.model.hit(Self::size(win), x, y) {
                    Some(Hit::Column(s)) => {
                        if self.model.sort == s {
                            self.model.descending = !self.model.descending;
                        } else {
                            self.model.sort = s;
                            self.model.descending = matches!(s, Sort::Cpu | Sort::Memory);
                        }
                        self.model.refresh_view();
                        win.invalidate();
                    }
                    Some(Hit::Row(k)) => {
                        let pid = self.model.sampler.rows[self.model.view[k]].pid;
                        self.model.selected = Some(pid);
                        self.model.end_armed = None;
                        self.model.status = None;
                        win.invalidate();
                    }
                    Some(Hit::EndTask) => self.end_task(win),
                    None => {}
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
                } else if k == 0x2E {
                    // Delete
                    self.end_task(win);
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
                    0x08 => {
                        self.model.query.pop();
                    }
                    c if c >= 0x20 && c != 0x7F => {
                        if let Some(c) = char::from_u32(c) {
                            self.model.query.push(c);
                        }
                    }
                    _ => return Some(0),
                }
                self.model.scroll = 0.0;
                self.model.refresh_view();
                win.invalidate();
                Some(0)
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_SAMPLE);
                win.kill_timer(TIMER_DISARM);
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [flag, path] if flag == "--snapshot" => snapshot(path),
        [] => run(),
        _ => {
            eprintln!("usage: crowshell-tasks [--snapshot out.png]");
            return ExitCode::from(2);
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

fn run() -> crow_win32::Result<()> {
    let class = WindowClass::register(CLASS)?;
    let opts = WindowOptions {
        title: "Tasks".into(),
        kind: Default::default(),
        width_dips: 980.0,
        height_dips: 680.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(
        &class,
        &opts,
        Box::new(App {
            model: Model::new()?,
            surface: None,
            tracking: false,
        }),
    )?;
    window.show();
    msg::run_message_loop();
    drop(window);
    Ok(())
}

/// Renders the window offscreen after two samples (one second apart) to review the design.
fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut m = Model::new()?;
    m.opaque = true;
    m.sample();
    std::thread::sleep(std::time::Duration::from_millis(1000));
    m.sample();
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = (980.0, 680.0);
    m.ensure_icons(size, d);
    if m.view.len() > 3 {
        m.selected = Some(m.sampler.rows[m.view[1]].pid);
        m.hover = Some(Hit::Row(3));
    }
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    m.renderer.snapshot(w, h, d, path, |c| m.draw(c))?;
    println!("tasks snapshot {path}: {} processes", m.sampler.rows.len());
    Ok(())
}
