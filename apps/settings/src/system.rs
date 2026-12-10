//! Settings > System: what this PC is (Windows, device, processor, memory, graphics, board,
//! displays, drives), read once when the page opens, with "Copy specs". The scores of the
//! Experience Index are with what they are of.

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::sysinfo::{self, Board, Cpu, Display, Gpu, Os};

use crate::page::Worker;
use crate::rating_page::{self, Scores};

const GAP: f32 = 12.0;
const LINE: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    CopySpecs,
}

struct Styles {
    big: TextStyle,
    sub: TextStyle,
    head: TextStyle,
    glyph: TextStyle,
    label: TextStyle,
    value: TextStyle,
    button: TextStyle,
}

/// What takes a moment to read.
enum News {
    Scores(Option<Scores>),
    /// With those of other PCs.
    Drives(Vec<crow_win32::files::Drive>),
}

pub struct SystemPage {
    os: Os,
    device: String,
    cpu: Cpu,
    memory: u64,
    gpus: Vec<Gpu>,
    board: Board,
    displays: Vec<Display>,
    drives: Vec<crow_win32::files::Drive>,
    worker: Worker<News>,
    scores: Option<Scores>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn gb(b: u64) -> String {
    let g = b as f64 / 1_073_741_824.0;
    if g >= 1024.0 {
        format!("{:.1} TB", g / 1024.0)
    } else if g >= 100.0 {
        format!("{g:.0} GB")
    } else {
        format!("{g:.1} GB")
    }
}

/// A card: title glyph and text, then label/value lines.
struct Card {
    glyph: char,
    title: &'static str,
    lines: Vec<(String, String)>,
    /// (used fraction, label) bars, for drives and memory.
    bars: Vec<(f32, String)>,
}

impl SystemPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            big: r.text_style(FONT_DISPLAY, 22.0, S, Align::Leading)?,
            sub: r.text_style(FONT, 12.5, N, Align::Leading)?,
            head: r.text_style(FONT, 13.0, S, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
            label: r.text_style(FONT, 11.5, N, Align::Leading)?,
            value: r.text_style(FONT, 12.0, N, Align::Leading)?,
            button: r.text_style(FONT, 12.0, S, Align::Center)?,
        };
        let mut p = Self {
            os: sysinfo::os(),
            device: sysinfo::device_name(),
            cpu: sysinfo::cpu(),
            memory: sysinfo::installed_memory(),
            gpus: sysinfo::gpus(),
            board: sysinfo::board(),
            displays: sysinfo::displays(),
            drives: crow_win32::files::drives_here(),
            worker: Worker::new(win),
            scores: None,
            st,
        };
        p.worker.run(|r| {
            r.send(News::Scores(rating_page::rated().map(|r| r.scores)));
            r.send(News::Drives(crow_win32::files::drives()));
        });
        if win.is_none() {
            p.woke();
        }
        Ok(p)
    }

    /// The scores have come, or the drives.
    pub fn woke(&mut self) {
        for n in self.worker.take() {
            match n {
                News::Scores(s) => self.scores = s,
                News::Drives(d) => self.drives = d,
            }
        }
    }

    /// A line for a score of the Experience Index, where this PC has one.
    fn score(&self, of: impl Fn(&Scores) -> Option<f32>) -> Option<(String, String)> {
        let n = self.scores.as_ref().and_then(of)?;
        Some(("Experience Index".into(), format!("{n:.1}")))
    }

    fn cards(&self) -> Vec<Card> {
        let mut out = Vec::new();
        let c = &self.cpu;
        let mut cpu = vec![("Model".into(), c.name.clone())];
        cpu.push((
            "Cores".into(),
            format!("{} cores · {} threads", c.cores, c.threads),
        ));
        if let Some(m) = c.mhz {
            cpu.push(("Base clock".into(), format!("{:.2} GHz", m as f32 / 1000.0)));
        }
        cpu.extend(self.score(|s| Some(s.processor)));
        out.push(Card {
            glyph: '\u{E950}',
            title: "Processor",
            lines: cpu,
            bars: Vec::new(),
        });
        let mut mem = vec![("Installed".into(), gb(self.memory))];
        let mut bars = Vec::new();
        if let Some(m) = crow_win32::procs::memory() {
            let used = m.total - m.available;
            mem.push(("Usable".into(), gb(m.total)));
            bars.push((
                used as f32 / m.total.max(1) as f32,
                format!("{} in use, {} available", gb(used), gb(m.available)),
            ));
        }
        mem.extend(self.score(|s| Some(s.memory)));
        out.push(Card {
            glyph: '\u{EEA0}',
            title: "Memory",
            lines: mem,
            bars,
        });
        let mut gpus = if self.gpus.is_empty() {
            vec![("Adapter".into(), "Not available".into())]
        } else {
            self.gpus
                .iter()
                .map(|g| (format!("{} video memory", gb(g.vram)), g.name.clone()))
                .collect()
        };
        if let Some((s, (a, b))) = self
            .scores
            .as_ref()
            .and_then(|s| Some(("Experience Index", (s.graphics?, s.gaming?))))
        {
            gpus.push((s.into(), format!("{a:.1} desktop \u{B7} {b:.1} games")));
        }
        out.push(Card {
            glyph: '\u{E7F4}',
            title: "Graphics",
            lines: gpus,
            bars: Vec::new(),
        });
        let mut board = Vec::new();
        if !self.board.board.is_empty() {
            board.push(("Motherboard".into(), self.board.board.clone()));
        }
        if !self.board.system.is_empty() && self.board.system != self.board.board {
            board.push(("System".into(), self.board.system.clone()));
        }
        if !self.board.bios.is_empty() {
            board.push(("BIOS".into(), self.board.bios.clone()));
        }
        out.push(Card {
            glyph: '\u{E964}',
            title: "Motherboard",
            lines: board,
            bars: Vec::new(),
        });
        out.push(Card {
            glyph: '\u{E7F8}',
            title: "Displays",
            lines: self
                .displays
                .iter()
                .map(|d| {
                    (
                        format!(
                            "{}{}",
                            d.name,
                            if d.primary { " · main display" } else { "" }
                        ),
                        format!(
                            "{}×{} · {:.0} Hz · {}% scale · {}",
                            d.width, d.height, d.hz, d.scale, d.connection
                        ),
                    )
                })
                .collect(),
            bars: Vec::new(),
        });
        out.push(Card {
            glyph: '\u{EDA2}',
            title: "Storage",
            lines: self.score(|s| Some(s.disk)).into_iter().collect(),
            bars: self
                .drives
                .iter()
                .filter_map(|d| {
                    let (free, total) = (d.free?, d.total?);
                    let label = if d.label.is_empty() {
                        "Local Disk"
                    } else {
                        &d.label
                    };
                    Some((
                        1.0 - free as f32 / total.max(1) as f32,
                        format!(
                            "{label} ({}) · {} free of {}",
                            d.root.trim_end_matches('\\'),
                            gb(free),
                            gb(total)
                        ),
                    ))
                })
                .collect(),
        });
        out
    }

    fn card_height(card: &Card) -> f32 {
        44.0 + card.lines.len() as f32 * (LINE * 2.0 + 4.0) + card.bars.len() as f32 * 34.0 + 8.0
    }

    fn header(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, 92.0)
    }

    fn copy_button(area: Rect) -> Rect {
        let h = Self::header(area);
        Rect::new(h.right() - 18.0 - 110.0, h.y + 18.0, 110.0, 32.0)
    }

    /// Height of the header and both card columns, for scrolling.
    pub fn content_height(&self, area: Rect) -> f32 {
        let mut ys = [0.0f32, 0.0];
        for card in self.cards() {
            let col = if ys[0] <= ys[1] { 0 } else { 1 };
            ys[col] += Self::card_height(&card) + GAP;
        }
        let _ = area;
        92.0 + GAP + ys[0].max(ys[1])
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        Self::copy_button(area)
            .contains(x, y)
            .then_some(Hit::CopySpecs)
    }

    /// The specs as plain text, for the clipboard.
    pub fn specs_text(&self) -> String {
        let mut s = format!(
            "{}\n{} {} (build {})\n",
            self.device, self.os.name, self.os.version, self.os.build
        );
        for card in self.cards() {
            s.push_str(&format!("\n{}\n", card.title));
            for (l, v) in &card.lines {
                s.push_str(&format!("  {l}: {v}\n"));
            }
            for (_, l) in &card.bars {
                s.push_str(&format!("  {l}\n"));
            }
        }
        s
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>, copied: bool) {
        // Header: device and Windows.
        let h = Self::header(area);
        c.fill_round_rect(h, 14.0, CARD);
        c.fill_round_rect(
            Rect::new(h.x + 18.0, h.y + 20.0, 52.0, 52.0),
            12.0,
            ACCENT.with_alpha(0.18),
        );
        c.text(
            &utf16("\u{E7F8}"),
            &self.st.glyph,
            Rect::new(h.x + 18.0, h.y + 20.0, 52.0, 52.0),
            ACCENT,
        );
        c.text(
            &utf16(&self.device),
            &self.st.big,
            Rect::new(h.x + 86.0, h.y + 16.0, h.w - 230.0, 32.0),
            TEXT,
        );
        let up = crate::uptime_text(crow_win32::procs::uptime_ms());
        c.text(
            &utf16(&format!(
                "{} · version {} · build {} · up {}",
                self.os.name, self.os.version, self.os.build, up
            )),
            &self.st.sub,
            Rect::new(h.x + 86.0, h.y + 50.0, h.w - 230.0, 22.0),
            MUTED,
        );
        let b = Self::copy_button(area);
        c.fill_round_rect(
            b,
            9.0,
            if hover == Some(Hit::CopySpecs) {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.08)
            },
        );
        c.text(
            &utf16(if copied { "Copied" } else { "Copy specs" }),
            &self.st.button,
            b,
            TEXT,
        );

        // Cards in two columns, each column filled top to bottom.
        let cards = self.cards();
        let col_w = (area.w - GAP) / 2.0;
        let mut ys = [h.bottom() + GAP, h.bottom() + GAP];
        for card in &cards {
            let col = if ys[0] <= ys[1] { 0 } else { 1 };
            let ch = Self::card_height(card);
            let r = Rect::new(area.x + col as f32 * (col_w + GAP), ys[col], col_w, ch);
            ys[col] += ch + GAP;
            self.draw_card(c, r, card);
        }
    }

    fn draw_card(&self, c: &mut Canvas<'_>, r: Rect, card: &Card) {
        c.fill_round_rect(r, 14.0, CARD);
        c.text(
            &utf16(&card.glyph.to_string()),
            &self.st.glyph,
            Rect::new(r.x + 14.0, r.y + 12.0, 22.0, 22.0),
            MUTED,
        );
        c.text(
            &utf16(card.title),
            &self.st.head,
            Rect::new(r.x + 44.0, r.y + 12.0, r.w - 60.0, 22.0),
            TEXT,
        );
        let mut y = r.y + 44.0;
        let w = r.w - 32.0;
        for (label, value) in &card.lines {
            c.text(
                &utf16(label),
                &self.st.label,
                Rect::new(r.x + 16.0, y, w, LINE),
                FAINT,
            );
            c.text(
                &utf16(value),
                &self.st.value,
                Rect::new(r.x + 16.0, y + LINE - 2.0, w, LINE),
                TEXT,
            );
            y += LINE * 2.0 + 4.0;
        }
        for (f, label) in &card.bars {
            c.text(
                &utf16(label),
                &self.st.label,
                Rect::new(r.x + 16.0, y, w, LINE),
                MUTED,
            );
            let bar = Rect::new(r.x + 16.0, y + LINE + 2.0, w, 6.0);
            c.fill_round_rect(bar, 3.0, BORDER);
            let color = if *f > 0.9 {
                RED
            } else if *f > 0.75 {
                AMBER
            } else {
                ACCENT
            };
            c.fill_round_rect(
                Rect::new(bar.x, bar.y, bar.w * f.clamp(0.0, 1.0), bar.h),
                3.0,
                color,
            );
            y += 34.0;
        }
    }
}
