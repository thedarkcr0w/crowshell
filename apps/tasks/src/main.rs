//! CrowShell Tasks: what is running and how loaded the system is (spec §7, Task Manager
//! replacement, standalone for now).
//!
//! A native window (Mica backdrop, dark mode, Direct2D in software) with summary cards for CPU
//! (with a minute of history), memory, processes and up time, and a process list:
//!
//! - **Apps**: processes grouped by app (display name from the executable), CPU and memory
//!   summed, split into apps with windows and background processes. End task ends all of an
//!   app's processes.
//! - **Details**: one row per process with its PID.
//!
//! Sortable by any column, searchable by name or PID. Processes that refuse a limited query show
//! "denied", never zero. End task needs a second click within 4 seconds to confirm.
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
mod view;

use std::collections::VecDeque;

use std::collections::HashMap;
use std::process::ExitCode;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Rect, Renderer, Surface, TextStyle,
};
use crow_win32::dwm::{self, Backdrop};
use crow_win32::msg::{self, *};
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi};

use sampler::{Sampler, bytes, uptime};
use view::{Item, Line, Mode, Sort};

const CLASS: &str = "CrowShell.Tasks";
const TIMER_SAMPLE: usize = 1;
const TIMER_DISARM: usize = 2;
const SAMPLE_MS: u32 = 1000;

use crow_theme::window::{BASE_MICA, BASE_OPAQUE, BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{
    ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, GREEN, MUTED, PURPLE, RED, TEXT,
};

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
const COL_PID: f32 = 92.0;
const COL_CPU: f32 = 84.0;
const COL_MEM: f32 = 116.0;
const ICON: f32 = 20.0;
const SEG_W: f32 = 104.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Mode(Mode),
    Column(Sort),
    Row(usize),
    EndTask,
}

struct Styles {
    title: TextStyle,
    search: TextStyle,
    seg: TextStyle,
    card_label: TextStyle,
    card_value: TextStyle,
    card_sub: TextStyle,
    col: TextStyle,
    col_r: TextStyle,
    section: TextStyle,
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
    /// Icons by lowercase executable path.
    icons: HashMap<String, Option<Image>>,
    icon_px: u32,
    query: String,
    mode: Mode,
    sort: Sort,
    descending: bool,
    lines: Vec<Line>,
    /// Selected item key (stays selected across samples).
    selected: Option<String>,
    hover: Option<Hit>,
    scroll: f32,
    end_armed: Option<String>,
    status: Option<String>,
    opaque: bool,
    perf: Option<crow_win32::perf::Counters>,
    hist: PerfHistory,
}

/// A minute of history per graph, newest last.
#[derive(Default)]
struct PerfHistory {
    cores: Vec<VecDeque<f32>>,
    memory: VecDeque<f32>,
    disk_read: VecDeque<f32>,
    disk_write: VecDeque<f32>,
    network: VecDeque<f32>,
    gpu: VecDeque<f32>,
    has_gpu: bool,
    last: crow_win32::perf::Sample,
    /// Readings still to drop after opening the counters.
    warmup: u8,
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() == sampler::HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

/// "12.3 MB/s", "840 KB/s".
fn rate(bytes_per_s: f64) -> String {
    let kb = bytes_per_s / 1024.0;
    if kb >= 1024.0 {
        format!("{:.1} MB/s", kb / 1024.0)
    } else {
        format!("{kb:.0} KB/s")
    }
}

impl Model {
    fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            title: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
            search: r.text_style(FONT, 13.0, N, Align::Leading)?,
            seg: r.text_style(FONT, 12.5, S, Align::Center)?,
            card_label: r.text_style(FONT, 11.0, N, Align::Leading)?,
            card_value: r.text_style(FONT_DISPLAY, 21.0, S, Align::Leading)?,
            card_sub: r.text_style(FONT, 11.0, N, Align::Leading)?,
            col: r.text_style(FONT, 11.5, S, Align::Leading)?,
            col_r: r.text_style(FONT, 11.5, S, Align::Trailing)?,
            section: r.text_style(FONT, 12.0, S, Align::Leading)?,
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
            icon_px: 0,
            query: String::new(),
            mode: Mode::Apps,
            sort: Sort::Cpu,
            descending: true,
            lines: Vec::new(),
            selected: None,
            hover: None,
            scroll: 0.0,
            end_armed: None,
            status: None,
            opaque: false,
            perf: None,
            hist: PerfHistory::default(),
        })
    }

    fn sample(&mut self) {
        self.sampler.sample();
        if self.mode == Mode::Performance {
            self.sample_perf();
        }
        self.refresh_view();
        if let Some(k) = &self.selected
            && !self
                .lines
                .iter()
                .any(|l| matches!(l, Line::Item(i) if &i.key == k))
        {
            self.selected = None;
        }
    }

    /// Reads the performance counters (opened the first time the view is shown).
    fn sample_perf(&mut self) {
        if self.perf.is_none() {
            match crow_win32::perf::Counters::open() {
                Ok(c) => {
                    // The first reading after opening is not settled (rate counters need two
                    // collections a moment apart): take it and drop it.
                    let _ = c.sample();
                    self.perf = Some(c);
                    self.hist.warmup = 1;
                    return;
                }
                Err(e) => {
                    self.status =
                        Some(format!("Performance counters unavailable: {}", e.message()));
                    return;
                }
            }
        }
        let Some(c) = &self.perf else { return };
        let s = c.sample();
        if self.hist.warmup > 0 {
            self.hist.warmup -= 1;
            return;
        }
        let h = &mut self.hist;
        if h.cores.len() != s.cores.len() {
            h.cores = vec![VecDeque::new(); s.cores.len()];
        }
        for (q, v) in h.cores.iter_mut().zip(&s.cores) {
            push(q, *v as f32);
        }
        if let Some(m) = self.sampler.memory {
            push(
                &mut h.memory,
                (m.total - m.available) as f32 / m.total.max(1) as f32 * 100.0,
            );
        }
        push(&mut h.disk_read, s.disk_read as f32);
        push(&mut h.disk_write, s.disk_write as f32);
        push(&mut h.network, s.network as f32);
        h.has_gpu = s.gpu.is_some();
        push(&mut h.gpu, s.gpu.unwrap_or(0.0) as f32);
        h.last = s;
    }

    fn refresh_view(&mut self) {
        self.lines = view::build(
            &self.sampler.rows,
            self.mode,
            &self.query,
            self.sort,
            self.descending,
        );
    }

    fn selected_item(&self) -> Option<&Item> {
        let k = self.selected.as_ref()?;
        self.lines.iter().find_map(|l| match l {
            Line::Item(i) if &i.key == k => Some(i),
            _ => None,
        })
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
        (self.lines.len() as f32 * ROW_H - self.table(size).h).max(0.0)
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

    fn segments(&self) -> [(Mode, Rect); 3] {
        let y = HEADER_Y + 4.0;
        [
            (Mode::Apps, Rect::new(M + 92.0, y, SEG_W, 32.0)),
            (Mode::Details, Rect::new(M + 92.0 + SEG_W, y, SEG_W, 32.0)),
            (
                Mode::Performance,
                Rect::new(M + 92.0 + 2.0 * SEG_W, y, SEG_W, 32.0),
            ),
        ]
    }

    fn end_button(&self, size: (f32, f32)) -> Rect {
        let w = if self.end_armed.is_some() {
            190.0
        } else {
            110.0
        };
        Rect::new(size.0 - M - w, size.1 - FOOTER_H + 12.0, w, 34.0)
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if self.end_button(size).contains(x, y) {
            return Some(Hit::EndTask);
        }
        if let Some((m, _)) = self.segments().iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Mode(*m));
        }
        if self.mode == Mode::Performance {
            return None;
        }
        if let Some((s, _)) = self.columns(size).iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Column(*s));
        }
        let t = self.table(size);
        if t.contains(x, y) {
            let i = ((y - t.y + self.scroll) / ROW_H) as usize;
            if matches!(self.lines.get(i), Some(Line::Item(_))) {
                return Some(Hit::Row(i));
            }
        }
        None
    }

    fn visible_lines(&self, size: (f32, f32)) -> core::ops::Range<usize> {
        let t = self.table(size);
        let first = (self.scroll / ROW_H) as usize;
        let count = (t.h / ROW_H) as usize + 2;
        first.min(self.lines.len())..(first + count).min(self.lines.len())
    }

    /// Loads icons for the rows about to be drawn.
    fn ensure_icons(&mut self, size: (f32, f32), d: u32) {
        let px = dpi::to_px(ICON, d).max(16) as u32;
        if px != self.icon_px {
            self.icons.clear();
            self.icon_px = px;
        }
        let paths: Vec<String> = self.lines[self.visible_lines(size)]
            .iter()
            .filter_map(|l| match l {
                Line::Item(i) => i.icon_path.clone(),
                Line::Header(_) => None,
            })
            .collect();
        for p in paths {
            let key = p.to_lowercase();
            if !self.icons.contains_key(&key) {
                let img = crow_win32::icon::file_icon_sized(&p, px)
                    .and_then(|i| self.renderer.image_from_icon(&i).ok());
                self.icons.insert(key, img);
            }
        }
    }

    fn icon_for(&self, item: &Item) -> Option<&Image> {
        let p = item.icon_path.as_ref()?;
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

        // Header: title, Apps/Details switch, search.
        c.text(
            &utf16("Tasks"),
            &self.st.title,
            Rect::new(M, HEADER_Y, 90.0, HEADER_H),
            TEXT,
        );
        let segs = self.segments();
        let track = Rect::new(segs[0].1.x, segs[0].1.y, 3.0 * SEG_W, 32.0);
        c.fill_round_rect(track, 10.0, CARD);
        for (mode, r) in segs {
            let on = self.mode == mode;
            if on {
                c.fill_round_rect(r.inset(3.0, 3.0), 8.0, CARD_HOVER);
            } else if self.hover == Some(Hit::Mode(mode)) {
                c.fill_round_rect(r.inset(3.0, 3.0), 8.0, CARD);
            }
            let label = match mode {
                Mode::Apps => "Apps",
                Mode::Details => "Details",
                Mode::Performance => "Performance",
            };
            c.text(
                &utf16(label),
                &self.st.seg,
                r,
                if on { TEXT } else { MUTED },
            );
        }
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

        self.draw_cards(c, size);

        if self.mode == Mode::Performance {
            self.draw_perf(c, size);
            self.draw_footer(c, size);
            return;
        }

        // Column headers.
        for (sort, r) in self.columns(size) {
            if self.hover == Some(Hit::Column(sort)) {
                c.fill_round_rect(r.inset(0.0, 2.0), 8.0, CARD);
            }
            let name = match (sort, self.mode) {
                (Sort::Name, _) => "Name",
                (Sort::Pid, Mode::Details) => "PID",
                (Sort::Pid, _) => "Processes",
                (Sort::Cpu, _) => "CPU",
                (Sort::Memory, _) => "Memory",
            };
            let arrow = match (self.sort == sort, self.descending) {
                (true, true) => " \u{2193}",
                (true, false) => " \u{2191}",
                _ => "",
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
        c.clip(t, |c| self.draw_rows(c, size));
        self.draw_footer(c, size);
    }

    fn draw_cards(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let w = size.0;
        let gap = 12.0;
        let cw = (w - 2.0 * M - 3.0 * gap) / 4.0;
        let card = |i: usize| Rect::new(M + i as f32 * (cw + gap), CARDS_Y, cw, CARDS_H);
        let s = &self.sampler;
        for i in 0..4 {
            c.fill_round_rect(card(i), 14.0, CARD);
        }
        let st = &self.st;
        let label = |c: &mut Canvas<'_>, r: Rect, t: &str| {
            c.text(
                &utf16(t),
                &st.card_label,
                Rect::new(r.x + 14.0, r.y + 10.0, r.w - 28.0, 16.0),
                MUTED,
            )
        };
        let value = |c: &mut Canvas<'_>, r: Rect, t: &str| {
            c.text(
                &utf16(t),
                &st.card_value,
                Rect::new(r.x + 14.0, r.y + 28.0, r.w - 28.0, 30.0),
                TEXT,
            )
        };
        let sub = |c: &mut Canvas<'_>, r: Rect, t: &str| {
            c.text(
                &utf16(t),
                &st.card_sub,
                Rect::new(r.x + 14.0, r.y + 60.0, r.w - 28.0, 16.0),
                MUTED,
            )
        };
        // CPU with a minute of history.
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
        // Memory with a bar.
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
        let r = card(2);
        label(c, r, "Processes");
        value(c, r, &s.rows.len().to_string());
        sub(
            c,
            r,
            &format!("{} threads · {} not readable", s.threads, s.denied),
        );
        let r = card(3);
        label(c, r, "Up time");
        value(c, r, &uptime(crow_win32::procs::uptime_ms()));
        sub(c, r, "since the last restart");
    }

    fn draw_rows(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let t = self.table(size);
        let cols = self.columns(size);
        for k in self.visible_lines(size) {
            let y = t.y + k as f32 * ROW_H - self.scroll;
            let rr = Rect::new(t.x, y, t.w, ROW_H);
            let item = match &self.lines[k] {
                Line::Header(title) => {
                    c.text(
                        &utf16(title),
                        &self.st.section,
                        Rect::new(rr.x + 12.0, y + 6.0, rr.w - 24.0, ROW_H - 6.0),
                        MUTED,
                    );
                    continue;
                }
                Line::Item(i) => i,
            };
            if self.selected.as_ref() == Some(&item.key) {
                c.fill_round_rect(rr.inset(0.0, 1.0), 8.0, SELECTED);
            } else if self.hover == Some(Hit::Row(k)) {
                c.fill_round_rect(rr.inset(0.0, 1.0), 8.0, CARD_HOVER);
            }
            let ir = Rect::new(rr.x + 12.0, y + (ROW_H - ICON) / 2.0, ICON, ICON);
            match self.icon_for(item) {
                Some(img) => c.image(img, ir, 1.0),
                None => {
                    c.fill_round_rect(ir, 5.0, CARD_HOVER);
                    c.text(&utf16("\u{E7C4}"), &self.st.glyph, ir, MUTED);
                }
            }
            let name_r = Rect::new(ir.right() + 10.0, y, cols[1].1.x - ir.right() - 18.0, ROW_H);
            c.text(&utf16(&item.name), &self.st.cell, name_r, TEXT);
            let cell = |c: &mut Canvas<'_>, col: Rect, t: &str, color: Color| {
                c.text(
                    &utf16(t),
                    &self.st.cell_r,
                    Rect::new(col.x, y, col.w - 12.0, ROW_H),
                    color,
                )
            };
            let pid_text = match self.mode {
                Mode::Details => item.pids[0].to_string(),
                _ => item.pids.len().to_string(),
            };
            cell(c, cols[1].1, &pid_text, MUTED);
            match item.cpu {
                Some(v) => cell(
                    c,
                    cols[2].1,
                    &format!("{v:.1}%"),
                    if v >= 10.0 { TEXT } else { MUTED },
                ),
                None => cell(c, cols[2].1, "denied", FAINT),
            }
            match item.private {
                Some(b) => cell(c, cols[3].1, &bytes(b), MUTED),
                None => cell(c, cols[3].1, "denied", FAINT),
            }
        }
    }

    /// One graph card: title, current value, gridlines and up to two series (area + line).
    #[allow(clippy::too_many_arguments)]
    fn chart(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        title: &str,
        value: &str,
        series: &[(&VecDeque<f32>, Color)],
        max: f32,
        compact: bool,
    ) {
        c.fill_round_rect(r, 12.0, CARD);
        let head = if compact { 18.0 } else { 34.0 };
        let (ts, vs) = if compact {
            (&self.st.card_sub, &self.st.card_sub)
        } else {
            (&self.st.section, &self.st.cell_r)
        };
        c.text(
            &utf16(title),
            ts,
            Rect::new(r.x + 10.0, r.y + 2.0, r.w * 0.6, head),
            MUTED,
        );
        let vr = Rect::new(r.x + r.w * 0.4, r.y + 2.0, r.w * 0.6 - 10.0, head);
        let vs_trailing = if compact { &self.st.cell_r } else { vs };
        c.text(&utf16(value), vs_trailing, vr, TEXT);
        let g = Rect::new(r.x + 10.0, r.y + head + 2.0, r.w - 20.0, r.h - head - 10.0);
        if !compact {
            for k in 1..4 {
                let y = g.y + g.h * k as f32 / 4.0;
                c.fill_rect(Rect::new(g.x, y, g.w, 1.0), BORDER.with_alpha(0.05));
            }
        }
        c.fill_rect(Rect::new(g.x, g.bottom(), g.w, 1.0), BORDER);
        let step = g.w / (sampler::HISTORY - 1) as f32;
        let max = max.max(1e-3);
        for (q, color) in series {
            let n = q.len();
            if n < 2 {
                continue;
            }
            let x0 = g.right() - (n - 1) as f32 * step;
            let y_of = |v: f32| g.bottom() - g.h * (v / max).clamp(0.0, 1.0);
            for (k, v) in q.iter().enumerate() {
                let x = x0 + k as f32 * step;
                let y = y_of(*v);
                c.fill_rect(
                    Rect::new(x - step / 2.0, y, step + 0.5, g.bottom() - y),
                    color.with_alpha(0.14),
                );
            }
            for (k, (a, b)) in q.iter().zip(q.iter().skip(1)).enumerate() {
                c.line(
                    (x0 + k as f32 * step, y_of(*a)),
                    (x0 + (k + 1) as f32 * step, y_of(*b)),
                    *color,
                    if compact { 1.2 } else { 1.6 },
                );
            }
        }
    }

    fn draw_perf(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let area = Rect::new(M, TABLE_Y, w - 2.0 * M, h - TABLE_Y - FOOTER_H - 10.0);
        let gap = 12.0;
        let top_h = (area.h * 0.58).floor();
        let hist = &self.hist;
        let s = &self.sampler;

        // CPU overall (from the sampler's history) and each logical processor.
        let cpu_r = Rect::new(area.x, area.y, area.w * 0.42, top_h);
        self.chart(
            c,
            cpu_r,
            "CPU",
            &format!("{:.0}%", s.cpu),
            &[(&s.history, ACCENT)],
            100.0,
            false,
        );
        let grid = Rect::new(
            cpu_r.right() + gap,
            area.y,
            area.right() - cpu_r.right() - gap,
            top_h,
        );
        let n = hist.cores.len().max(1);
        let cols = (n as f32).sqrt().ceil() as usize;
        let rows = n.div_ceil(cols);
        let (cw, ch) = (
            (grid.w - (cols - 1) as f32 * 6.0) / cols as f32,
            (grid.h - (rows - 1) as f32 * 6.0) / rows as f32,
        );
        if hist.cores.is_empty() {
            c.fill_round_rect(grid, 12.0, CARD);
            c.text(
                &utf16("Collecting per-processor data…"),
                &self.st.footer,
                grid.inset(14.0, 0.0),
                MUTED,
            );
        }
        for (i, q) in hist.cores.iter().enumerate() {
            let r = Rect::new(
                grid.x + (i % cols) as f32 * (cw + 6.0),
                grid.y + (i / cols) as f32 * (ch + 6.0),
                cw,
                ch,
            );
            let v = q.back().copied().unwrap_or(0.0);
            self.chart(
                c,
                r,
                &format!("CPU {i}"),
                &format!("{v:.0}%"),
                &[(q, ACCENT)],
                100.0,
                true,
            );
        }

        // Memory, disk, network, GPU.
        let by = area.y + top_h + gap;
        let bh = area.bottom() - by;
        let bw = (area.w - 3.0 * gap) / 4.0;
        let b = |i: usize| Rect::new(area.x + i as f32 * (bw + gap), by, bw, bh);
        let mem_text = match s.memory {
            Some(m) => format!("{} / {}", bytes(m.total - m.available), bytes(m.total)),
            None => "unavailable".into(),
        };
        self.chart(
            c,
            b(0),
            "Memory",
            &mem_text,
            &[(&hist.memory, GREEN)],
            100.0,
            false,
        );
        let disk_max = hist
            .disk_read
            .iter()
            .chain(&hist.disk_write)
            .copied()
            .fold(1_048_576.0f32, f32::max);
        let disk_text = format!(
            "R {} · W {}",
            rate(hist.last.disk_read),
            rate(hist.last.disk_write)
        );
        self.chart(
            c,
            b(1),
            "Disk",
            &disk_text,
            &[(&hist.disk_read, ACCENT), (&hist.disk_write, RED)],
            disk_max,
            false,
        );
        let net_max = hist.network.iter().copied().fold(262_144.0f32, f32::max);
        self.chart(
            c,
            b(2),
            "Network",
            &rate(hist.last.network),
            &[(&hist.network, PURPLE)],
            net_max,
            false,
        );
        let gpu_text = match hist.last.gpu {
            Some(g) => format!("{g:.0}%"),
            None => "unavailable".into(),
        };
        self.chart(
            c,
            b(3),
            "GPU (3D)",
            &gpu_text,
            &[(&hist.gpu, AMBER)],
            100.0,
            false,
        );
    }

    fn draw_footer(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let fy = h - FOOTER_H;
        c.fill_rect(Rect::new(M, fy, w - 2.0 * M, 1.0), BORDER);
        if self.mode == Mode::Performance {
            let note = self.status.clone().unwrap_or_else(|| {
                "Performance counters, sampled once a second while this view is open".into()
            });
            c.text(
                &utf16(&note),
                &self.st.footer,
                Rect::new(M + 4.0, fy, w - 2.0 * M, FOOTER_H),
                MUTED,
            );
            return;
        }
        let sel = self.selected_item();
        let status = self.status.clone().unwrap_or_else(|| match sel {
            Some(i) if i.pids.len() == 1 => format!("Selected: {} (PID {})", i.name, i.pids[0]),
            Some(i) => format!("Selected: {} ({} processes)", i.name, i.pids.len()),
            None => "Click a column to sort · type to search".to_string(),
        });
        c.text(
            &utf16(&status),
            &self.st.footer,
            Rect::new(M + 4.0, fy, w - 2.0 * M - 220.0, FOOTER_H),
            MUTED,
        );
        let b = self.end_button(size);
        let enabled = sel.is_some();
        let label = match (self.end_armed.is_some(), sel) {
            (true, Some(i)) if i.pids.len() > 1 => {
                format!("Confirm: end {} processes", i.pids.len())
            }
            (true, _) => "Confirm end task".to_string(),
            _ => "End task".to_string(),
        };
        let bg = match (
            self.end_armed.is_some(),
            enabled,
            self.hover == Some(Hit::EndTask),
        ) {
            (true, _, _) => RED,
            (false, true, true) => RED.with_alpha(0.85),
            (false, true, false) => RED.with_alpha(0.65),
            (false, false, _) => CARD,
        };
        c.fill_round_rect(b, 10.0, bg);
        c.text(
            &utf16(&label),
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
        let items: Vec<usize> = (0..m.lines.len())
            .filter(|&i| matches!(m.lines[i], Line::Item(_)))
            .collect();
        if items.is_empty() {
            return;
        }
        let cur = m.selected.as_ref().and_then(|k| {
            items
                .iter()
                .position(|&i| matches!(&m.lines[i], Line::Item(it) if &it.key == k))
        });
        let next = match cur {
            Some(c) => (c as isize + delta).clamp(0, items.len() as isize - 1) as usize,
            None => 0,
        };
        let line = items[next];
        if let Line::Item(it) = &m.lines[line] {
            m.selected = Some(it.key.clone());
        }
        let t = m.table(Self::size(win));
        let top = line as f32 * ROW_H;
        if top < m.scroll {
            m.scroll = top;
        } else if top + ROW_H > m.scroll + t.h {
            m.scroll = top + ROW_H - t.h;
        }
        m.end_armed = None;
        m.status = None;
        win.invalidate();
    }

    fn end_task(&mut self, win: Win) {
        let Some(item) = self.model.selected_item().cloned() else {
            return;
        };
        if self.model.end_armed.as_ref() != Some(&item.key) {
            self.model.end_armed = Some(item.key);
            win.set_timer(TIMER_DISARM, 4000);
            win.invalidate();
            return;
        }
        win.kill_timer(TIMER_DISARM);
        self.model.end_armed = None;
        let mut failed = Vec::new();
        for pid in &item.pids {
            if let Err(e) = crow_win32::procs::terminate(*pid) {
                failed.push(format!("PID {pid}: {}", e.message()));
            }
        }
        self.model.status = Some(if failed.is_empty() {
            format!("Ended {}", item.name)
        } else {
            format!(
                "Could not end {} of {}: {}",
                failed.len(),
                item.pids.len(),
                failed[0]
            )
        });
        self.model.sample();
        win.invalidate();
    }

    fn set_mode(&mut self, win: Win, mode: Mode) {
        if self.model.mode != mode {
            self.model.mode = mode;
            self.model.status = None;
            if mode == Mode::Performance {
                self.model.sample_perf();
            } else {
                self.model.perf = None; // close the counters when not shown
            }
            self.model.selected = None;
            self.model.end_armed = None;
            self.model.scroll = 0.0;
            self.model.refresh_view();
            win.invalidate();
        }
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
                    Some(Hit::Mode(mode)) => self.set_mode(win, mode),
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
                        if let Some(Line::Item(i)) = self.model.lines.get(k) {
                            self.model.selected = Some(i.key.clone());
                        }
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
    let app = App {
        model: Model::new()?,
        surface: None,
        tracking: false,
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

/// Renders the window offscreen after two samples (one second apart) to review the design.
/// `CROWSHELL_SNAPSHOT_MODE=details` shows the Details view.
fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut m = Model::new()?;
    m.opaque = true;
    match std::env::var("CROWSHELL_SNAPSHOT_MODE").as_deref() {
        Ok("details") => m.mode = Mode::Details,
        Ok("performance") => m.mode = Mode::Performance,
        _ => {}
    }
    m.sample();
    let rounds = if m.mode == Mode::Performance { 12 } else { 1 };
    for _ in 0..rounds {
        std::thread::sleep(std::time::Duration::from_millis(500));
        m.sample();
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = (980.0, 680.0);
    m.ensure_icons(size, d);
    if let Some(Line::Item(i)) = m.lines.get(2) {
        m.selected = Some(i.key.clone());
    }
    m.hover = Some(Hit::Row(4));
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    m.renderer.snapshot(w, h, d, path, |c| m.draw(c))?;
    println!(
        "tasks snapshot {path}: {} processes, {} lines",
        m.sampler.rows.len(),
        m.lines.len()
    );
    Ok(())
}
