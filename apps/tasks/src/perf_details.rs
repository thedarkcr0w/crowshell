//! The detail grid under a device's figures on the Performance page, from the sensors
//! (`sensors`), and the CPU's clocks view: the clock of each logical processor.

use std::collections::VecDeque;

use crow_render::{Canvas, Color, Rect};
use crow_theme::{FAINT, MUTED, TEXT};

use crate::chrome::LAYER_BORDER;
use crate::perf_page::{Device, graph};
use crate::sensors::{Section, Unit, Value};
use crate::{Model, utf16};

const ROW_H: f32 = 21.0;
const TOP: f32 = 14.0;
/// The graph keeps at least this much height: details give way first.
const GRAPH_MIN: f32 = 230.0;

/// What a device's grid holds.
enum Details {
    /// Label and value, in two columns; `true` takes the whole width.
    Pairs(Vec<(String, String, bool)>),
    /// Column titles with their share of the width, then the rows.
    Table(Vec<(&'static str, f32)>, Vec<Vec<String>>),
}

impl Details {
    /// Lines it takes, title line included.
    fn lines(&self) -> usize {
        match self {
            Details::Pairs(p) => {
                let (mut lines, mut left) = (0, false);
                for (_, _, wide) in p {
                    if *wide {
                        lines += 1;
                        left = false;
                    } else if left {
                        left = false;
                    } else {
                        lines += 1;
                        left = true;
                    }
                }
                lines
            }
            Details::Table(_, rows) => rows.len() + 1,
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Details::Pairs(p) => p.is_empty(),
            Details::Table(_, r) => r.is_empty(),
        }
    }
}

/// A sensor's value now, when it has one.
fn now(s: &Section, name: &str) -> Option<String> {
    s.rows
        .iter()
        .find(|r| r.name == name)
        .filter(|r| !matches!(r.value, Value::Missing(_)))
        .map(|r| r.now())
}

impl Model {
    fn details(&self, d: Device) -> Details {
        let sec = |k: &str| self.sensors.section(k);
        // (label, sensor), each shown when that sensor has a value.
        let pick = |s: Option<&Section>, list: &[(&str, &str)]| -> Vec<(String, String, bool)> {
            let Some(s) = s else { return Vec::new() };
            list.iter()
                .filter_map(|(label, name)| Some((label.to_string(), now(s, name)?, false)))
                .collect()
        };
        match d {
            Device::Cpu => {
                let s = sec("cpu");
                let mut p = pick(
                    s,
                    &[
                        ("Package power", "Package power"),
                        ("L1 data cache", "L1 data cache"),
                        ("Cores power", "All cores power"),
                        ("L1 instruction cache", "L1 instruction cache"),
                        ("Highest clock", "Highest effective clock"),
                        ("L2 cache", "L2 cache"),
                        ("Context switches", "Context switches"),
                        ("L3 cache", "L3 cache"),
                        ("Interrupts", "Interrupts"),
                        ("Socket", "Socket"),
                        ("DPC time, busiest", "DPC time, busiest processor"),
                        ("Sockets, NUMA nodes", "Sockets and NUMA nodes"),
                        ("Parked processors", "Parked processors"),
                        ("Virtualization", "Virtualization"),
                        ("System calls", "System calls"),
                        ("Microcode", "Microcode"),
                    ],
                );
                if let Some(t) = s.and_then(|s| now(s, "Instruction sets")) {
                    p.push(("Instruction sets".into(), t, true));
                }
                Details::Pairs(p)
            }
            Device::Memory => {
                let s = sec("memory");
                let mut p = pick(
                    s,
                    &[
                        ("Compressed, held in", "Compressed, held in"),
                        ("Hard faults", "Hard faults (read from disk)"),
                        ("Standby", "Standby"),
                        ("Page faults", "Page faults"),
                        ("Modified", "Modified"),
                        ("Pages written", "Pages written to disk"),
                        ("Free and zeroed", "Free and zeroed"),
                        ("Slots used", "Slots used"),
                    ],
                );
                for r in s.map(|s| s.rows.as_slice()).unwrap_or_default() {
                    if r.name.contains("DIMM") || r.name.contains("CHANNEL") {
                        p.push((r.name.clone(), r.now(), true));
                    }
                }
                Details::Pairs(p)
            }
            Device::Disk => {
                let head = vec![
                    ("Drive", 0.27),
                    ("Temp.", 0.08),
                    ("Active", 0.08),
                    ("Read", 0.115),
                    ("Write", 0.115),
                    ("Read latency", 0.125),
                    ("Write latency", 0.125),
                    ("Queue", 0.09),
                ];
                let rows = self
                    .sensors
                    .sections
                    .iter()
                    .filter(|s| s.key.starts_with("drive:"))
                    .map(|s| {
                        let v = |n: &str| now(s, n).unwrap_or_else(|| "–".into());
                        vec![
                            s.title.clone(),
                            v("Temperature"),
                            v("Active time"),
                            v("Read speed"),
                            v("Write speed"),
                            v("Read latency"),
                            v("Write latency"),
                            v("Queue length"),
                        ]
                    })
                    .collect();
                Details::Table(head, rows)
            }
            Device::Network => {
                let name = self.perf.adapter_name();
                let s = name.and_then(|n| sec(&format!("net:{n}")));
                Details::Pairs(pick(
                    s,
                    &[
                        ("Link used", "Link used"),
                        ("Round trip to router", "Round trip to the router"),
                        ("Packets received", "Packets received"),
                        ("Router", "Router"),
                        ("Packets sent", "Packets sent"),
                        ("DNS servers", "DNS servers"),
                        ("Errors", "Errors"),
                        ("Received in all", "Received in all"),
                        ("Packets dropped", "Packets dropped"),
                        ("Sent in all", "Sent in all"),
                        ("Largest packet (MTU)", "Largest packet (MTU)"),
                    ],
                ))
            }
            Device::Gpu => {
                let s = self
                    .sensors
                    .sections
                    .iter()
                    .find(|s| s.key.starts_with("gpu:"));
                let mut p = pick(
                    s,
                    &[
                        ("Clocks held by", "Clocks held by"),
                        ("Driver", "Driver"),
                        ("Performance state", "Performance state"),
                        ("Video BIOS", "Video BIOS"),
                        ("Video clock", "Video clock"),
                        ("Highest core clock", "Highest core clock"),
                        ("Fan speed", "Fan 1 speed"),
                        ("Power limits", "Power limit range"),
                        ("Encoder load", "Video encoder load"),
                        ("PCIe link", "PCIe link"),
                        ("Decoder load", "Video decoder load"),
                        ("PCIe received", "PCIe received by the card"),
                        ("Core voltage", "Core voltage"),
                    ],
                );
                if let Some(g) = sec("gpu-programs") {
                    let top: Vec<String> = g
                        .rows
                        .iter()
                        .take(4)
                        .map(|r| format!("{} {}", r.name, r.now()))
                        .collect();
                    if !top.is_empty() {
                        p.push(("Video memory, most".into(), top.join("   "), true));
                    }
                }
                Details::Pairs(p)
            }
        }
    }

    /// The height the grid takes, given how much there is above the least the graph needs.
    pub fn details_height(&self, d: Device, room: f32) -> f32 {
        let room = room - GRAPH_MIN;
        let x = self.details(d);
        let fit = ((room - TOP) / ROW_H).floor().max(0.0) as usize;
        let lines = x.lines().min(fit);
        if x.is_empty() || lines < 2 {
            0.0
        } else {
            TOP + lines as f32 * ROW_H
        }
    }

    pub fn draw_details(&self, c: &mut Canvas<'_>, d: Device, r: Rect) {
        let st = &self.st;
        c.fill_rect(Rect::new(r.x, r.y, r.w, 1.0), LAYER_BORDER);
        let mut y = r.y + TOP - 4.0;
        let cell = |c: &mut Canvas<'_>, t: &str, x: f32, y: f32, w: f32, color: Color| {
            c.text(
                &utf16(t),
                &st.small,
                Rect::new(x, y, (w - 8.0).max(0.0), ROW_H),
                color,
            );
        };
        match self.details(d) {
            Details::Pairs(p) => {
                let half = r.w / 2.0;
                let mut left = false; // the left column of this line is taken
                for (k, v, wide) in p {
                    if wide && left {
                        left = false;
                        y += ROW_H;
                    }
                    if y + ROW_H > r.bottom() + 4.0 {
                        break;
                    }
                    let x = if left { r.x + half } else { r.x };
                    let w = if wide { r.w } else { half };
                    cell(c, &k, x, y, 140.0, MUTED);
                    cell(c, &v, x + 140.0, y, w - 140.0, TEXT);
                    if wide || left {
                        y += ROW_H;
                        left = false;
                    } else {
                        left = true;
                    }
                }
            }
            Details::Table(head, rows) => {
                let mut x = r.x;
                for (t, f) in &head {
                    cell(c, t, x, y, f * r.w, FAINT);
                    x += f * r.w;
                }
                for row in rows {
                    y += ROW_H;
                    if y + ROW_H > r.bottom() + 4.0 {
                        break;
                    }
                    let mut x = r.x;
                    for (i, (t, (_, f))) in row.iter().zip(&head).enumerate() {
                        cell(c, t, x, y, f * r.w, if i == 0 { MUTED } else { TEXT });
                        x += f * r.w;
                    }
                }
            }
        }
    }

    /// The grid as text, for Copy.
    pub fn details_text(&self, d: Device) -> String {
        let mut out = String::new();
        match self.details(d) {
            Details::Pairs(p) => {
                for (k, v, _) in p {
                    out.push_str(&format!("{k}: {v}\n"));
                }
            }
            Details::Table(head, rows) => {
                let titles: Vec<&str> = head.iter().map(|h| h.0).collect();
                out.push_str(&format!("{}\n", titles.join("\t")));
                for r in rows {
                    out.push_str(&format!("{}\n", r.join("\t")));
                }
            }
        }
        out
    }

    /// A minute of each logical processor's clock.
    pub fn draw_clocks(&self, c: &mut Canvas<'_>, r: Rect) {
        let st = &self.st;
        let rows = self
            .sensors
            .section("cpu-clock")
            .map(|s| s.rows.as_slice())
            .unwrap_or_default();
        let label = |c: &mut Canvas<'_>, left: &str, right: &str| {
            c.text(
                &utf16(left),
                &st.small,
                Rect::new(r.x, r.y - 20.0, r.w * 0.7, 18.0),
                MUTED,
            );
            c.text(
                &utf16(right),
                &st.small_r,
                Rect::new(r.x + r.w * 0.5, r.y - 20.0, r.w * 0.5, 18.0),
                MUTED,
            );
        };
        if rows.is_empty() {
            label(c, "Reading the clocks…", "");
            return;
        }
        let most = rows.iter().map(|x| x.max).fold(0.0, f64::max) as f32;
        label(
            c,
            "Effective clock over 60 seconds, each logical processor",
            &format!("0 to {}", Unit::Mhz.format(most as f64)),
        );
        let n = rows.len();
        // Near the shape of the space, and no line left half empty.
        let ideal = (n as f32 * r.w / r.h.max(1.0) / 1.6).sqrt();
        let cols = (1..=n)
            .filter(|k| n.is_multiple_of(*k))
            .min_by(|a, b| {
                let off = |k: usize| (k as f32 / ideal).ln().abs();
                off(*a).total_cmp(&off(*b))
            })
            .unwrap_or(1);
        let lines = n.div_ceil(cols);
        let gap = 4.0;
        let cw = (r.w - (cols - 1) as f32 * gap) / cols as f32;
        let ch = (r.h - (lines - 1) as f32 * gap) / lines as f32;
        let color = Color::rgba(76, 182, 245, 1.0);
        for (i, x) in rows.iter().enumerate() {
            let g = Rect::new(
                r.x + (i % cols) as f32 * (cw + gap),
                r.y + (i / cols) as f32 * (ch + gap),
                cw,
                ch,
            );
            let q: &VecDeque<f32> = &x.history;
            graph(c, g, &[(q, color)], most * 1.15, Device::Cpu, false);
            let mhz = x.number().unwrap_or(0.0);
            c.text(
                &utf16(&format!("CPU {i}   {:.2} GHz", mhz / 1000.0)),
                &st.small,
                Rect::new(g.x + 6.0, g.y + 2.0, g.w - 10.0, 17.0),
                TEXT,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_fill_two_columns() {
        let p = |wide: &[bool]| {
            Details::Pairs(
                wide.iter()
                    .map(|w| (String::new(), String::new(), *w))
                    .collect(),
            )
            .lines()
        };
        assert_eq!(p(&[]), 0);
        assert_eq!(p(&[false, false, false]), 2);
        assert_eq!(p(&[false, true, false, false]), 3);
    }
}
