//! Drawing the latency tab: figures in tiles, the cache curve, and the heat map of the time
//! between processors.

use crow_render::{Canvas, Color, Rect};
use crow_theme::{ACCENT, AMBER, FAINT, GREEN, MUTED, TEXT};

use crate::chrome::{FIELD, LAYER_BORDER};
use crate::{Model, utf16};

use super::latency::{Results, size_text};

const TILE_H: f32 = 78.0;
const GAP: f32 = 12.0;
const NOTE_H: f32 = 34.0;
/// The curve's and the heat map's cards.
const CARD_H: f32 = 384.0;
/// A busy processor makes the figures worse than the hardware is.
const BUSY_PCT: f32 = 25.0;

struct Tile {
    name: &'static str,
    value: String,
    note: String,
}

/// The time to reach something `share` of a cache big.
fn near(r: &Results, bytes: usize) -> Option<f32> {
    r.curve
        .iter()
        .filter(|(b, _)| *b <= bytes)
        .max_by_key(|(b, _)| *b)
        .map(|(_, ns)| *ns)
}

/// "0.9 ns", "14 ns".
fn ns(v: f32) -> String {
    if v < 10.0 {
        format!("{v:.1} ns")
    } else {
        format!("{v:.0} ns")
    }
}

/// `busiest` is the highest share of a processor that went to DPCs and to interrupts.
fn tiles(r: &Results, busiest: (Option<f64>, Option<f64>)) -> Vec<Tile> {
    let dash = || "–".to_string();
    let mut v = Vec::new();
    for (i, name) in ["L1 cache", "L2 cache", "L3 cache"].into_iter().enumerate() {
        let Some(size) = r.caches[i] else { continue };
        // Only once the walk has passed that size; half of the cache, so all of it fits.
        let reached = r.curve.iter().any(|(b, _)| *b >= size / 2);
        v.push(Tile {
            name,
            // Well inside the last cache: its far end is also the end of the address cache.
            value: near(r, if i == 2 { size / 4 } else { size / 2 })
                .filter(|_| reached)
                .map_or_else(dash, ns),
            note: size_text(size),
        });
    }
    let past = r.caches[2].or(r.caches[1]).unwrap_or(0) * 2;
    let memory = r
        .curve
        .last()
        .filter(|(b, _)| past > 0 && *b >= past)
        .map(|(_, v)| *v);
    v.push(Tile {
        name: "Memory",
        value: memory.map_or_else(dash, ns),
        note: "at random, 4 KB pages".into(),
    });
    v.push(Tile {
        name: "Memory read",
        value: r
            .bandwidth
            .map_or_else(dash, |b| format!("{:.1} GB/s", b[0])),
        note: r
            .bandwidth_one
            .map_or_else(|| "all cores".into(), |b| format!("one core {:.1}", b[0])),
    });
    v.push(Tile {
        name: "Memory write",
        value: r
            .bandwidth
            .map_or_else(dash, |b| format!("{:.1} GB/s", b[1])),
        note: r
            .bandwidth_one
            .map_or_else(|| "all cores".into(), |b| format!("one core {:.1}", b[1])),
    });
    v.push(Tile {
        name: "Memory copy",
        value: r
            .bandwidth
            .map_or_else(dash, |b| format!("{:.1} GB/s", b[2])),
        note: r
            .bandwidth_one
            .map_or_else(|| "all cores".into(), |b| format!("one core {:.1}", b[2])),
    });
    v.push(Tile {
        name: "Read 4 KB from the drive",
        value: match &r.disk {
            Some(Ok(s)) => format!("{:.0} µs", s.median),
            Some(Err(_)) => "failed".into(),
            None => dash(),
        },
        note: match &r.disk {
            Some(Ok(s)) => format!(
                "{} 99% {:.0}, worst {:.0} µs",
                r.disk_letter, s.p99, s.worst
            ),
            Some(Err(e)) => e.clone(),
            None => "past Windows' cache".into(),
        },
    });
    v.push(Tile {
        name: "Sleep of 1 ms takes",
        value: r.sleep.map_or_else(dash, |s| format!("{:.2} ms", s.median)),
        note: r
            .sleep
            .map_or_else(|| "timer".into(), |s| format!("worst {:.2} ms", s.worst)),
    });
    v.push(Tile {
        name: "Waking a thread",
        value: r.wake.map_or_else(dash, |s| format!("{:.1} µs", s.median)),
        note: r.wake.map_or_else(
            || "scheduler".into(),
            |s| format!("99% {:.1}, worst {:.0} µs", s.p99, s.worst),
        ),
    });
    v.push(Tile {
        name: "Longest pause",
        value: if r.stalls.is_empty() {
            dash()
        } else {
            let each: Vec<String> = r.stalls.iter().map(|s| format!("{:.0}", s.2)).collect();
            format!("{} µs", each.join(" / "))
        },
        note: if r.stalls.is_empty() {
            "of a busy thread".into()
        } else {
            let each: Vec<String> = r.stalls.iter().map(|s| format!("CPU {}", s.0)).collect();
            format!("of a busy thread, {}", each.join(" / "))
        },
    });
    v.push(Tile {
        name: "Highest DPC / interrupt time",
        value: match busiest {
            (Some(d), Some(i)) => format!("{d:.1} / {i:.1}%"),
            _ => dash(),
        },
        note: "busiest processor, so far".into(),
    });
    v
}

fn tile_columns(w: f32) -> usize {
    ((w + GAP) / (158.0 + GAP)).floor().clamp(2.0, 6.0) as usize
}

impl Model {
    fn latency_height(&self, a: Rect) -> f32 {
        let n = tiles(&self.sensors.latency.results, (None, None)).len();
        let rows = n.div_ceil(tile_columns(a.w)) as f32;
        let cards = if a.w < 700.0 { 2.0 } else { 1.0 };
        NOTE_H + rows * (TILE_H + GAP) + cards * (CARD_H + GAP)
    }

    pub(super) fn latency_max_scroll(&self, a: Rect) -> f32 {
        (self.latency_height(a) - a.h).max(0.0)
    }

    pub(super) fn draw_latency(&self, c: &mut Canvas<'_>, a: Rect) {
        c.clip(a, |c| {
            let o = Rect::new(a.x, a.y - self.scroll, a.w, a.h);
            self.draw_latency_body(c, o);
        });
    }

    fn draw_latency_body(&self, c: &mut Canvas<'_>, a: Rect) {
        let st = &self.sensors.styles;
        let l = &self.sensors.latency;
        let r = &l.results;
        // What it is doing, or what to know before it starts.
        let busy = self.sampler.cpu;
        let (note, color) = match (&l.step, &l.ended) {
            (Some(s), _) => (format!("{s}…  {:.0}%", l.done * 100.0), TEXT),
            (None, _) if busy > BUSY_PCT => (
                format!("The processor is {busy:.0}% busy now: figures will look worse than the hardware is"),
                AMBER,
            ),
            (None, Some(e)) => (e.clone(), MUTED),
            (None, None) => (
                "Run measures the caches, memory, cores, timers and the system drive: about five seconds with every core busy for some of it".into(),
                MUTED,
            ),
        };
        c.text(
            &utf16(&note),
            &st.small,
            Rect::new(a.x + 4.0, a.y, a.w - 8.0, NOTE_H - 10.0),
            color,
        );
        if l.running() {
            let bar = Rect::new(a.x, a.y + NOTE_H - 8.0, a.w, 3.0);
            c.fill_round_rect(bar, 1.5, FIELD);
            c.fill_round_rect(Rect::new(bar.x, bar.y, bar.w * l.done, 3.0), 1.5, ACCENT);
        }
        // Tiles.
        let cols = tile_columns(a.w);
        let w = (a.w - (cols - 1) as f32 * GAP) / cols as f32;
        let most = |name: &str| self.sensors.row("cpu", name).map(|r| r.max);
        let list = tiles(
            r,
            (
                most("DPC time, busiest processor"),
                most("Interrupt time, busiest processor"),
            ),
        );
        let mut y = a.y + NOTE_H;
        for (i, t) in list.iter().enumerate() {
            let p = Rect::new(
                a.x + (i % cols) as f32 * (w + GAP),
                y + (i / cols) as f32 * (TILE_H + GAP),
                w,
                TILE_H,
            );
            card(c, p);
            let line = |c: &mut Canvas<'_>, top: f32, h: f32, t: &str, st, color| {
                c.text(
                    &utf16(t),
                    st,
                    Rect::new(p.x + 12.0, p.y + top, p.w - 20.0, h),
                    color,
                );
            };
            line(c, 6.0, 18.0, t.name, &st.small, MUTED);
            let dim = t.value == "–";
            line(
                c,
                23.0,
                30.0,
                &t.value,
                &st.big,
                if dim { FAINT } else { TEXT },
            );
            line(c, 54.0, 18.0, &t.note, &st.small, FAINT);
        }
        y += list.len().div_ceil(cols) as f32 * (TILE_H + GAP);
        // The curve and the heat map, side by side when there is room.
        let (curve, map) = if a.w < 700.0 {
            (
                Rect::new(a.x, y, a.w, CARD_H),
                Rect::new(a.x, y + CARD_H + GAP, a.w, CARD_H),
            )
        } else {
            let half = (a.w - GAP) / 2.0;
            (
                Rect::new(a.x, y, half, CARD_H),
                Rect::new(a.x + half + GAP, y, half, CARD_H),
            )
        };
        self.draw_curve(c, curve, r);
        self.draw_map(c, map, r);
    }

    /// Time to reach memory against how much is in use: both scales by powers of two.
    fn draw_curve(&self, c: &mut Canvas<'_>, p: Rect, r: &Results) {
        let st = &self.sensors.styles;
        card(c, p);
        heading(
            c,
            st,
            p,
            "Cache and memory latency",
            "nanoseconds by data size",
        );
        let g = Rect::new(p.x + 44.0, p.y + 48.0, p.w - 64.0, p.h - 48.0 - 34.0);
        let (x_lo, x_hi) = (12.0f32, 28.5f32);
        let (y_lo, y_hi) = (-1.0f32, 8.0f32); // 0.5 ns to 256 ns
        let px = |b: f32| g.x + (b.log2() - x_lo) / (x_hi - x_lo) * g.w;
        let py = |v: f32| g.bottom() - (v.max(0.5).log2() - y_lo) / (y_hi - y_lo) * g.h;
        for k in 0..=8 {
            let v = 2f32.powi(k);
            c.fill_rect(Rect::new(g.x, py(v), g.w, 1.0), LAYER_BORDER);
            c.text(
                &utf16(&format!("{v:.0}")),
                &st.small_r,
                Rect::new(p.x, py(v) - 9.0, 36.0, 18.0),
                FAINT,
            );
        }
        for (b, t) in [
            (12, "4 KB"),
            (15, "32 KB"),
            (18, "256 KB"),
            (21, "2 MB"),
            (24, "16 MB"),
            (27, "128 MB"),
        ] {
            let x = px(2f32.powi(b));
            c.text(
                &utf16(t),
                &st.tiny_c,
                Rect::new(x - 30.0, g.bottom() + 6.0, 60.0, 16.0),
                FAINT,
            );
        }
        // Where each cache ends.
        for (i, size) in r.caches.iter().enumerate() {
            let Some(s) = size else { continue };
            let x = px(*s as f32);
            c.fill_rect(Rect::new(x, g.y, 1.0, g.h), GREEN.with_alpha(0.35));
            c.text(
                &utf16(&format!("L{}", i + 1)),
                &st.tiny_c,
                Rect::new(x - 30.0, g.y - 14.0, 28.0, 14.0),
                GREEN.with_alpha(0.9),
            );
        }
        let pts: Vec<(f32, f32)> = r
            .curve
            .iter()
            .map(|(b, v)| (px(*b as f32), py(*v)))
            .collect();
        if pts.len() >= 2 {
            c.polyline(&pts, ACCENT, 2.0);
        }
        for (k, ((x, y), (_, v))) in pts.iter().zip(&r.curve).enumerate() {
            c.fill_ellipse(*x, *y, 3.0, 3.0, ACCENT);
            // Every other number, above the line, and the last.
            if k % 3 == 0 || k + 1 == pts.len() {
                let t = if *v < 10.0 {
                    format!("{v:.1}")
                } else {
                    format!("{v:.0}")
                };
                c.text(
                    &utf16(&t),
                    &st.tiny_c,
                    Rect::new(x - 20.0, y - 18.0, 40.0, 14.0),
                    TEXT,
                );
            }
        }
        if pts.is_empty() {
            empty(c, st, g);
        }
    }

    /// The time one processor takes to see what another wrote, every pair.
    fn draw_map(&self, c: &mut Canvas<'_>, p: Rect, r: &Results) {
        let st = &self.sensors.styles;
        card(c, p);
        heading(
            c,
            st,
            p,
            "Between processors",
            "nanoseconds for one to see what another wrote",
        );
        let n = r.cores.len();
        let g = Rect::new(p.x + 30.0, p.y + 60.0, p.w - 46.0, p.h - 74.0);
        if n == 0 {
            empty(c, st, g);
            return;
        }
        let known = || {
            r.cores
                .iter()
                .flatten()
                .copied()
                .filter(|v| v.is_finite() && *v > 0.0)
        };
        let lo = known().fold(f32::MAX, f32::min);
        let hi = known().fold(lo + 1.0, f32::max);
        let (cw, ch) = (g.w / n as f32, g.h / n as f32);
        let numbers = cw >= 19.0 && ch >= 12.0;
        for i in 0..n {
            let label = utf16(&i.to_string());
            c.text(
                &label,
                &st.tiny_c,
                Rect::new(g.x + i as f32 * cw, g.y - 15.0, cw, 14.0),
                FAINT,
            );
            c.text(
                &label,
                &st.tiny_c,
                Rect::new(p.x + 6.0, g.y + i as f32 * ch, 22.0, ch),
                FAINT,
            );
            for k in 0..n {
                let v = r.cores[i][k];
                let cell = Rect::new(
                    g.x + k as f32 * cw + 0.5,
                    g.y + i as f32 * ch + 0.5,
                    cw - 1.0,
                    ch - 1.0,
                );
                if i == k || v == 0.0 || !v.is_finite() {
                    c.fill_round_rect(cell, 2.0, FIELD);
                    continue;
                }
                // A logarithmic scale: pairs of one core are ten times closer than others.
                let t = ((v / lo).ln() / (hi / lo).ln().max(0.01)).clamp(0.0, 1.0);
                c.fill_round_rect(cell, 2.0, map_color(t));
                if numbers {
                    c.text(
                        &utf16(&format!("{v:.0}")),
                        &st.tiny_c,
                        cell,
                        Color::rgba(255, 255, 255, 0.92),
                    );
                }
            }
        }
    }
}

/// Near is dark blue, far is orange.
fn map_color(t: f32) -> Color {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    Color {
        r: mix(18.0, 214.0) / 255.0,
        g: mix(66.0, 96.0) / 255.0,
        b: mix(112.0, 60.0) / 255.0,
        a: mix(0.75, 0.95),
    }
}

fn card(c: &mut Canvas<'_>, p: Rect) {
    c.fill_round_rect(p, 8.0, FIELD);
    c.stroke_round_rect(p.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);
}

fn heading(c: &mut Canvas<'_>, st: &super::Styles, p: Rect, title: &str, note: &str) {
    c.text(
        &utf16(title),
        &st.title,
        Rect::new(p.x + 14.0, p.y + 8.0, p.w * 0.5, 22.0),
        TEXT,
    );
    c.text(
        &utf16(note),
        &st.small_r,
        Rect::new(p.x + p.w * 0.4, p.y + 8.0, p.w * 0.6 - 14.0, 22.0),
        FAINT,
    );
}

fn empty(c: &mut Canvas<'_>, st: &super::Styles, g: Rect) {
    c.text(
        &utf16("not measured yet"),
        &st.tab,
        Rect::new(g.x, g.y + g.h / 2.0 - 12.0, g.w, 24.0),
        FAINT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_wait_for_what_was_measured() {
        let mut r = Results {
            caches: [Some(48 << 10), Some(1 << 20), Some(96 << 20)],
            curve: vec![(4096, 0.9), (16 << 10, 0.9), (32 << 10, 1.0)],
            ..Default::default()
        };
        let t = tiles(&r, (None, None));
        assert_eq!(t[0].value, "0.9 ns");
        assert_eq!((t[1].value.as_str(), t[3].value.as_str()), ("–", "–"));
        r.curve.push((240 << 20, 84.0));
        let t = tiles(&r, (None, None));
        assert_eq!(t[3].value, "84 ns");
    }
}
