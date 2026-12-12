//! The system monitor behind the dock's PC card (Lucent's "System monitor"): a minute of CPU,
//! memory, GPU and network history, per-core load, GPU sensors (temperature, power, fan,
//! clock, VRAM), the top apps by memory and the drives.
//!
//! Its own window and handler, like the background apps panel: the dock fills the [`Mailbox`]
//! and posts [`SHOW`] (open there) or [`UPDATE`] (new data, every 2 s while open). The panel
//! posts [`PICKED`] (`wparam` 1: open Tasks) and [`CLOSED`] back. It takes focus while open and
//! closes on Esc, a click elsewhere, or a pick.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::nvidia::Sensors;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crate::place::Spot;

pub const SHOW: u32 = WM_APP + 60;
pub const UPDATE: u32 = WM_APP + 61;
pub const PICKED: u32 = WM_APP + 62;
pub const CLOSED: u32 = WM_APP + 63;
pub const HIDE: u32 = WM_APP + 64;
const FRAME: u32 = WM_APP + 65;

/// `wparam` of [`PICKED`].
pub const PICK_TASKS: usize = 1;

const W: f32 = 460.0;
const PAD: f32 = 12.0;
const GAP: f32 = 8.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const HEADER: f32 = 36.0;
const BLOCK_H: f32 = 132.0;
const ROW: f32 = 20.0;
const BUTTON_H: f32 = 32.0;

/// What the panel shows. Histories are oldest first, one value per sample (2 s).
#[derive(Clone, Default)]
pub struct Snapshot {
    pub cpu: Vec<f32>,
    pub ram: Vec<f32>,
    pub gpu: Vec<f32>,
    pub down: Vec<f32>,
    pub up: Vec<f32>,
    pub cores: Vec<f32>,
    pub cpu_name: String,
    /// CPU temperature from the firmware's thermal zones; `None` when it reports none.
    pub cpu_temp: Option<f32>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub gpu_name: String,
    pub sensors: Option<Sensors>,
    /// (name, processes, private bytes), largest first.
    pub top: Vec<(String, usize, u64)>,
    /// (root, free, total).
    pub drives: Vec<(String, u64, u64)>,
}

pub struct Request {
    pub snap: Snapshot,
    /// Where it opens.
    pub spot: Spot,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

struct Styles {
    title: TextStyle,
    faint: TextStyle,
    head: TextStyle,
    head_r: TextStyle,
    small: TextStyle,
    small_r: TextStyle,
    button: TextStyle,
    glyph: TextStyle,
}

pub struct Panel {
    mailbox: Mailbox,
    renderer: Renderer,
    st: Styles,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    snap: Snapshot,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    visible: bool,
    hover_button: bool,
    frame_pending: bool,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1_073_741_824.0)
}

/// Of drives, which are larger: "506 GB", "1.8 TB".
fn large(b: u64) -> String {
    match b as f64 / 1_073_741_824.0 {
        g if g < 100.0 => gb(b),
        g if g < 1000.0 => format!("{g:.0} GB"),
        g => format!("{:.1} TB", g / 1024.0),
    }
}

fn rate(bps: f32) -> String {
    if bps >= 1_048_576.0 {
        format!("{:.1} MB/s", bps / 1_048_576.0)
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{bps:.0} B/s")
    }
}

/// Green-amber-red by load, like Lucent's usage colors.
fn usage_color(v: f32, base: Color) -> Color {
    if v > 90.0 {
        RED
    } else if v > 75.0 {
        AMBER
    } else {
        base
    }
}

fn temp_color(c: f32) -> Color {
    if c >= 85.0 {
        RED
    } else if c >= 70.0 {
        AMBER
    } else {
        GREEN
    }
}

impl Panel {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            title: r.text_style(FONT, 13.0, S, Align::Leading)?,
            faint: r.text_style(FONT, 11.0, N, Align::Trailing)?,
            head: r.text_style(FONT, 11.5, S, Align::Leading)?,
            head_r: r.text_style(FONT, 11.5, S, Align::Trailing)?,
            small: r.text_style(FONT, 10.5, N, Align::Leading)?,
            small_r: r.text_style(FONT, 10.5, N, Align::Trailing)?,
            button: r.text_style(FONT, 11.5, S, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
        };
        Ok(Self {
            mailbox,
            renderer: r,
            st,
            surface: None,
            appear: Default::default(),
            snap: Snapshot::default(),
            reply_to: None,
            rect: None,
            visible: false,
            hover_button: false,
            frame_pending: false,
        })
    }

    fn list_rows(&self) -> (usize, usize) {
        (self.snap.top.len().min(5), self.snap.drives.len().min(6))
    }

    fn size(&self) -> (f32, f32) {
        let (t, d) = self.list_rows();
        let h = HEADER
            + 2.0 * (BLOCK_H + GAP)
            + (30.0 + t as f32 * ROW + 6.0)
            + GAP
            + (30.0 + d as f32 * (ROW + 4.0) + 6.0)
            + GAP
            + BUTTON_H
            + PAD;
        (W, h)
    }

    fn button(&self) -> Rect {
        let (w, h) = self.size();
        Rect::new(
            MARGIN + PAD,
            MARGIN + h - PAD - BUTTON_H,
            w - 2.0 * PAD,
            BUTTON_H,
        )
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    fn take(&mut self) -> Option<Spot> {
        let req = self.mailbox.borrow_mut().take()?;
        self.snap = req.snap;
        self.reply_to = Some(req.reply_to);
        Some(req.spot)
    }

    fn place(&mut self, win: Win, at: Spot) {
        let (pw, ph) = self.size();
        let d = at.fit(win, pw, ph);
        let w = dpi::to_px(pw + 2.0 * MARGIN, d);
        let h = dpi::to_px(ph + 2.0 * MARGIN, d);
        self.rect = Some(at.window(w, h, dpi::to_px(MARGIN, d)));
    }

    fn show(&mut self, win: Win) {
        let Some(at) = self.take() else { return };
        self.place(win, at);
        self.visible = true;
        self.hover_button = false;
        self.appear.begin(win, at.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("system monitor: activation refused");
        }
    }

    fn update(&mut self, win: Win) {
        let Some(at) = self.take() else { return };
        if self.visible {
            // The list lengths may change the height: keep the bottom edge where it is.
            self.place(win, at);
            self.request_frame(win);
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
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
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("system monitor draw failed: {e}");
        }
    }

    fn sparkline(c: &mut Canvas<'_>, r: Rect, values: &[f32], max: f32, color: Color) {
        c.fill_round_rect(r, 4.0, Color::rgba(0, 0, 0, 0.18));
        if values.len() < 2 || max <= 0.0 {
            return;
        }
        let n = 30usize.max(values.len());
        let step = r.w / (n - 1) as f32;
        let x0 = r.right() - step * (values.len() - 1) as f32;
        let y = |v: f32| r.bottom() - 2.0 - (v / max).clamp(0.0, 1.0) * (r.h - 4.0);
        // A soft fill under the line: thin columns.
        for (i, v) in values.iter().enumerate() {
            let x = x0 + i as f32 * step;
            let top = y(*v);
            // The first and the last one, half of it.
            let (from, to) = ((x - step / 2.0).max(x0), (x + step / 2.0).min(r.right()));
            c.fill_rect(
                Rect::new(from, top, to - from, r.bottom() - top),
                color.with_alpha(0.12),
            );
        }
        for w in values.windows(2).enumerate() {
            let (i, pair) = w;
            let xa = x0 + i as f32 * step;
            c.line((xa, y(pair[0])), (xa + step, y(pair[1])), color, 1.6);
        }
    }

    fn block(
        &self,
        c: &mut Canvas<'_>,
        r: Rect,
        glyph: &str,
        color: Color,
        title: &str,
        value: &str,
    ) {
        c.fill_round_rect(r, 10.0, CARD);
        c.text(
            &utf16(glyph),
            &self.st.glyph,
            Rect::new(r.x + 10.0, r.y + 6.0, 16.0, 20.0),
            color,
        );
        c.text(
            &utf16(title),
            &self.st.head,
            Rect::new(r.x + 30.0, r.y + 6.0, r.w - 114.0, 20.0),
            TEXT,
        );
        c.text(
            &utf16(value),
            &self.st.head_r,
            Rect::new(r.x, r.y + 6.0, r.w - 10.0, 20.0),
            TEXT,
        );
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let (pw, ph) = self.size();
        let p = Rect::new(MARGIN, MARGIN, pw, ph);
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        let s = &self.snap;
        c.text(
            &utf16("System monitor"),
            &self.st.title,
            Rect::new(p.x + PAD + 2.0, p.y, 200.0, HEADER),
            TEXT,
        );
        c.text(
            &utf16("last minute"),
            &self.st.faint,
            Rect::new(p.x, p.y, p.w - PAD - 2.0, HEADER),
            FAINT,
        );

        let bw = (pw - 2.0 * PAD - GAP) / 2.0;
        let x0 = p.x + PAD;
        let x1 = x0 + bw + GAP;
        let y0 = p.y + HEADER;
        let y1 = y0 + BLOCK_H + GAP;
        let inner = |r: Rect| Rect::new(r.x + 10.0, r.y + 30.0, r.w - 20.0, 34.0);
        let small_line = |c: &mut Canvas<'_>, r: Rect, dy: f32, text: &str, color: Color| {
            c.text(
                &utf16(text),
                &self.st.small,
                Rect::new(r.x + 10.0, r.y + dy, r.w - 20.0, 16.0),
                color,
            );
        };

        // CPU: history, cores, temperature.
        let r = Rect::new(x0, y0, bw, BLOCK_H);
        let cpu_now = s.cpu.last().copied().unwrap_or(0.0);
        self.block(c, r, "\u{E950}", ACCENT, "CPU", &format!("{cpu_now:.0}%"));
        Self::sparkline(c, inner(r), &s.cpu, 100.0, ACCENT);
        if !s.cores.is_empty() {
            let area = Rect::new(r.x + 10.0, r.y + 70.0, r.w - 20.0, 22.0);
            let cw = area.w / s.cores.len() as f32;
            for (i, v) in s.cores.iter().enumerate() {
                let h = (v / 100.0).clamp(0.08, 1.0) * area.h;
                c.fill_round_rect(
                    Rect::new(
                        area.x + i as f32 * cw + 0.5,
                        area.bottom() - h,
                        (cw - 1.5).max(1.0),
                        h,
                    ),
                    1.5,
                    usage_color(*v, ACCENT),
                );
            }
        }
        match s.cpu_temp {
            Some(t) => small_line(c, r, 100.0, &format!("{t:.0} °C"), temp_color(t)),
            None => small_line(c, r, 100.0, "Temperature not reported by this PC", FAINT),
        }
        small_line(c, r, 114.0, &s.cpu_name, MUTED);

        // Memory.
        let r = Rect::new(x1, y0, bw, BLOCK_H);
        self.block(
            c,
            r,
            "\u{EEA0}",
            PURPLE,
            "Memory",
            &format!("{} / {}", gb(s.ram_used), gb(s.ram_total)),
        );
        let ram_gb: Vec<f32> = s
            .ram
            .iter()
            .map(|v| v / 100.0 * s.ram_total as f32)
            .collect();
        Self::sparkline(c, inner(r), &ram_gb, s.ram_total as f32, PURPLE);
        let pct = s.ram.last().copied().unwrap_or(0.0);
        let bar = Rect::new(r.x + 10.0, r.y + 76.0, r.w - 20.0, 5.0);
        c.fill_round_rect(bar, 2.5, BORDER);
        c.fill_round_rect(
            Rect::new(bar.x, bar.y, bar.w * pct / 100.0, bar.h),
            2.5,
            usage_color(pct, PURPLE),
        );
        small_line(c, r, 88.0, &format!("{pct:.0}% in use"), MUTED);
        small_line(
            c,
            r,
            104.0,
            &format!("{} available", gb(s.ram_total.saturating_sub(s.ram_used))),
            FAINT,
        );

        // GPU: history, VRAM, sensors.
        let r = Rect::new(x0, y1, bw, BLOCK_H);
        let gpu_now = s
            .sensors
            .and_then(|x| x.load_pct.map(|v| v as f32))
            .or(s.gpu.last().copied());
        let title = if s.gpu_name.is_empty() {
            "GPU"
        } else {
            &s.gpu_name
        };
        let title = title
            .trim_start_matches("NVIDIA ")
            .trim_start_matches("GeForce ");
        self.block(
            c,
            r,
            "\u{E7F4}",
            GREEN,
            title,
            &gpu_now.map_or("—".into(), |v| format!("{v:.0}%")),
        );
        Self::sparkline(c, inner(r), &s.gpu, 100.0, GREEN);
        if let Some(se) = s.sensors {
            if let Some((used, total)) = se.memory {
                let bar = Rect::new(r.x + 10.0, r.y + 72.0, r.w - 20.0, 4.0);
                c.fill_round_rect(bar, 2.0, BORDER);
                c.fill_round_rect(
                    Rect::new(
                        bar.x,
                        bar.y,
                        bar.w * used as f32 / total.max(1) as f32,
                        bar.h,
                    ),
                    2.0,
                    GREEN,
                );
                small_line(
                    c,
                    r,
                    80.0,
                    &format!("VRAM {} / {}", gb(used), gb(total)),
                    MUTED,
                );
            }
            if let Some(t) = se.temp_c {
                c.text(
                    &utf16(&format!("{t} °C")),
                    &self.st.head,
                    Rect::new(r.x + 10.0, r.y + 96.0, 60.0, 16.0),
                    temp_color(t as f32),
                );
            }
            let mut parts = Vec::new();
            if let Some(w) = se.power_w {
                parts.push(format!("{w:.0} W"));
            }
            if let Some(f) = se.fan_pct {
                parts.push(format!("fan {f}%"));
            }
            if let Some(m) = se.core_mhz {
                parts.push(format!("{m} MHz"));
            }
            c.text(
                &utf16(&parts.join(" · ")),
                &self.st.small_r,
                Rect::new(r.x, r.y + 96.0, r.w - 10.0, 16.0),
                MUTED,
            );
            small_line(c, r, 114.0, "GPU sensors from the NVIDIA driver", FAINT);
        } else {
            small_line(c, r, 88.0, "Sensors not available for this GPU", FAINT);
        }

        // Network.
        let r = Rect::new(x1, y1, bw, BLOCK_H);
        self.block(c, r, "\u{E896}", GREEN, "Network", "");
        let max = s
            .down
            .iter()
            .chain(s.up.iter())
            .fold(1024.0f32, |m, v| m.max(*v));
        Self::sparkline(
            c,
            Rect::new(r.x + 10.0, r.y + 30.0, r.w - 20.0, 26.0),
            &s.down,
            max,
            GREEN,
        );
        Self::sparkline(
            c,
            Rect::new(r.x + 10.0, r.y + 60.0, r.w - 20.0, 20.0),
            &s.up,
            max,
            ACCENT,
        );
        let down = s.down.last().copied().unwrap_or(0.0);
        let up = s.up.last().copied().unwrap_or(0.0);
        small_line(c, r, 88.0, &format!("\u{2193} {}", rate(down)), GREEN);
        small_line(c, r, 104.0, &format!("\u{2191} {}", rate(up)), ACCENT);

        // Top apps by memory.
        let (tn, dn) = self.list_rows();
        let y2 = y1 + BLOCK_H + GAP;
        let r = Rect::new(x0, y2, pw - 2.0 * PAD, 30.0 + tn as f32 * ROW + 6.0);
        self.block(c, r, "\u{EEA0}", PURPLE, "Top apps by memory", "");
        let top_max = s.top.first().map_or(1, |t| t.2.max(1));
        for (i, (name, n, bytes)) in s.top.iter().take(tn).enumerate() {
            let y = r.y + 30.0 + i as f32 * ROW;
            let label = if *n > 1 {
                format!("{name} ({n})")
            } else {
                name.clone()
            };
            c.text(
                &utf16(&label),
                &self.st.small,
                Rect::new(r.x + 10.0, y, 150.0, ROW),
                TEXT,
            );
            let bar = Rect::new(r.x + 166.0, y + ROW / 2.0 - 2.0, r.w - 166.0 - 80.0, 4.0);
            c.fill_round_rect(bar, 2.0, BORDER);
            c.fill_round_rect(
                Rect::new(bar.x, bar.y, bar.w * *bytes as f32 / top_max as f32, bar.h),
                2.0,
                PURPLE,
            );
            c.text(
                &utf16(&gb(*bytes)),
                &self.st.small_r,
                Rect::new(r.x, y, r.w - 10.0, ROW),
                MUTED,
            );
        }

        // Drives.
        let y3 = r.bottom() + GAP;
        let r = Rect::new(x0, y3, pw - 2.0 * PAD, 30.0 + dn as f32 * (ROW + 4.0) + 6.0);
        self.block(c, r, "\u{EDA2}", ACCENT, "Drives", "");
        for (i, (root, free, total)) in s.drives.iter().take(dn).enumerate() {
            let y = r.y + 30.0 + i as f32 * (ROW + 4.0);
            let used = 1.0 - *free as f32 / (*total).max(1) as f32;
            c.text(
                &utf16(root.trim_end_matches('\\')),
                &self.st.head,
                Rect::new(r.x + 10.0, y, 30.0, ROW),
                TEXT,
            );
            let bar = Rect::new(r.x + 42.0, y + ROW / 2.0 - 2.0, r.w - 42.0 - 150.0, 4.0);
            c.fill_round_rect(bar, 2.0, BORDER);
            c.fill_round_rect(
                Rect::new(bar.x, bar.y, bar.w * used.clamp(0.0, 1.0), bar.h),
                2.0,
                if used > 0.9 { RED } else { ACCENT },
            );
            c.text(
                &utf16(&format!("{} free of {}", large(*free), large(*total))),
                &self.st.small_r,
                Rect::new(r.x, y, r.w - 10.0, ROW),
                MUTED,
            );
        }

        // Tasks.
        let b = self.button();
        c.fill_round_rect(b, 9.0, if self.hover_button { CARD_HOVER } else { CARD });
        c.text(&utf16("Open Tasks"), &self.st.button, b, TEXT);
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }
}

impl WindowHandler for Panel {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => {
                self.hide(win);
                Some(0)
            }
            SHOW => {
                self.show(win);
                Some(0)
            }
            UPDATE => {
                self.update(win);
                Some(0)
            }
            HIDE => {
                self.hide(win);
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN if m.vkey() == VK_ESCAPE.0 => {
                self.hide(win);
                Some(0)
            }
            // Enter and Space: its button.
            WM_KEYDOWN if [0x0D, 0x20].contains(&m.vkey()) => {
                self.hide(win);
                if let Some(to) = self.reply_to {
                    to.post(PICKED, PICK_TASKS, 0);
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.button().contains(x, y);
                if h != self.hover_button {
                    self.hover_button = h;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                let (pw, ph) = self.size();
                if self.button().contains(x, y) {
                    self.hide(win);
                    if let Some(to) = self.reply_to {
                        to.post(PICKED, PICK_TASKS, 0);
                    }
                } else if !Rect::new(MARGIN, MARGIN, pw, ph).contains(x, y) {
                    self.hide(win);
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the panel with sample data to a PNG, for design review.
pub fn snapshot(path: &str, snap: Snapshot) -> crow_win32::Result<()> {
    let mut p = Panel::new(Default::default())?;
    p.snap = snap;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (pw, ph) = p.size();
    let (w, h) = (
        dpi::to_px(pw + 2.0 * MARGIN, d) as u32,
        dpi::to_px(ph + 2.0 * MARGIN, d) as u32,
    );
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("system monitor snapshot {path}");
    Ok(())
}
