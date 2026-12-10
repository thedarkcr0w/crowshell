//! The processor, the memory and the network in one thin line. Read every two seconds, only
//! while it can be seen.

use std::time::Instant;

use crow_render::{Align, Canvas};
use crow_theme::FONT_DISPLAY;
use crow_win32::{hw, procs};

use crate::gadget::{Cx, Gadget, Kit, Look, Seen};
use crate::options::Control;
use crate::store::Opts;
use crate::style::{Ink, Shade, Sheet, Tone, cap, face, look_controls};

const T_READ: usize = 1;
const READ_MS: u32 = 2000;
/// How often it looks whether it can be seen again, while it cannot.
const COVERED_MS: u32 = 10_000;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Reading {
    /// Percent.
    cpu: u64,
    memory: u64,
    /// Bytes a second.
    down: f64,
    up: f64,
}

/// "1.2 MB/s", in few characters.
fn speed(bytes: f64) -> String {
    let k = bytes / 1024.0;
    match k {
        k if k < 1.0 => "0 KB/s".into(),
        k if k < 999.5 => format!("{k:.0} KB/s"),
        k if k < 10.0 * 1024.0 => format!("{:.1} MB/s", k / 1024.0),
        k if k < 999.5 * 1024.0 => format!("{:.0} MB/s", k / 1024.0),
        k => format!("{:.1} GB/s", k / 1024.0 / 1024.0),
    }
}

pub struct Strip {
    opts: Opts,
    ink: Ink,
    sheet: Sheet,
    now: Reading,
    times: Option<(u64, u64)>,
    /// When the network was read, and its totals.
    net: Option<(Instant, u64, u64)>,
}

impl Strip {
    pub fn new(kit: &Kit, opts: &Opts) -> Self {
        let mut s = Self {
            opts: opts.clone(),
            ink: Ink::read(opts, ("white", "accent", Shade::Soft)),
            sheet: Sheet::default(),
            now: Reading::default(),
            times: None,
            net: None,
        };
        s.compose(kit);
        s
    }

    fn read(&mut self) -> Reading {
        let times = procs::system_times();
        let cpu = match (self.times, times) {
            (Some(a), Some(b)) => {
                let (idle, busy) = (b.0.saturating_sub(a.0), b.1.saturating_sub(a.1));
                (busy * 100 + (idle + busy) / 2)
                    .checked_div(idle + busy)
                    .unwrap_or(0)
            }
            _ => 0,
        };
        self.times = times;
        let memory = procs::memory().map_or(0, |m| {
            (m.total.saturating_sub(m.available) * 100)
                .checked_div(m.total)
                .unwrap_or(0)
        });
        let (mut down, mut up) = (0.0, 0.0);
        if self.opts.is_on("network", true) {
            let all = hw::net::interfaces();
            let i: u64 = all.iter().map(|a| a.in_bytes).sum();
            let o: u64 = all.iter().map(|a| a.out_bytes).sum();
            let now = Instant::now();
            if let Some((at, i0, o0)) = self.net {
                let s = (now - at).as_secs_f64().max(0.1);
                down = i.saturating_sub(i0) as f64 / s;
                up = o.saturating_sub(o0) as f64 / s;
            }
            self.net = Some((now, i, o));
        }
        Reading {
            cpu,
            memory,
            down,
            up,
        }
    }

    fn compose(&mut self, kit: &Kit) {
        let o = &self.opts;
        let name = face(o, FONT_DISPLAY, 13.0, 600).spaced(2.0);
        let value = face(o, FONT_DISPLAY, 18.0, 300);
        let n = &self.now;
        let mut parts = Vec::new();
        if o.is_on("cpu", true) {
            parts.push(("CPU", format!("{} %", n.cpu), "100 %"));
        }
        if o.is_on("memory", true) {
            parts.push(("RAM", format!("{} %", n.memory), "100 %"));
        }
        if o.is_on("network", true) {
            parts.push(("\u{2193}", speed(n.down), "0000 KB/s"));
            parts.push(("\u{2191}", speed(n.up), "0000 KB/s"));
        }
        let h = cap(kit, &value).ceil();
        let mut s = Sheet::new(0.0, h + 6.0);
        let mut x = 0.0;
        for (i, (label, text, room)) in parts.iter().enumerate() {
            if i > 0 {
                x += 26.0;
            }
            x += s.text(kit, label, &name, (x, h), Align::Leading, Tone::Mark(1.0));
            x += 10.0;
            s.text(kit, text, &value, (x, h), Align::Leading, Tone::Main(1.0));
            // As wide as it gets, so that nothing jumps.
            x += kit.line(room, &value).map_or(0.0, |l| l.width);
        }
        s.w = x.max(20.0).ceil();
        self.sheet = s.fitted(&self.ink);
    }

    fn tick(&mut self, cx: &mut Cx<'_>) {
        let seen = cx.seen();
        cx.set_paused(seen != Seen::Yes);
        match seen {
            Seen::Yes => {
                cx.win.set_timer(T_READ, READ_MS);
                let now = self.read();
                if now != self.now {
                    self.now = now;
                    self.compose(cx.kit);
                    cx.redraw = true;
                }
            }
            Seen::Covered => {
                cx.win.set_timer(T_READ, COVERED_MS);
                (self.times, self.net) = (None, None);
            }
            Seen::Off => cx.win.kill_timer(T_READ),
        }
    }
}

impl Gadget for Strip {
    fn size(&self) -> (f32, f32) {
        self.sheet.size()
    }

    fn solid(&self) -> bool {
        true
    }

    fn ink(&mut self) -> Option<&mut Ink> {
        Some(&mut self.ink)
    }

    fn draw(&self, c: &mut Canvas<'_>, _kit: &Kit, _look: Look) {
        self.sheet.draw(c, &self.ink);
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.tick(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.tick(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.tick(cx);
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        let mut v = vec![
            Control::switch("cpu", "Processor", true),
            Control::switch("memory", "Memory", true),
            Control::switch("network", "Network", true),
        ];
        v.extend(look_controls(("white", "accent"), true));
        v
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        self.opts = cx.opts.clone();
        self.ink = Ink::read(cx.opts, ("white", "accent", Shade::Soft));
        self.compose(cx.kit);
        cx.redraw = true;
    }

    fn show_sample(&mut self, kit: &Kit) {
        self.now = Reading {
            cpu: 7,
            memory: 41,
            down: 2.4e6,
            up: 118e3,
        };
        self.compose(kit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_are_short() {
        assert_eq!(speed(0.0), "0 KB/s");
        assert_eq!(speed(118.0 * 1024.0), "118 KB/s");
        assert_eq!(speed(2.4 * 1024.0 * 1024.0), "2.4 MB/s");
        assert_eq!(speed(112.0 * 1024.0 * 1024.0), "112 MB/s");
    }
}
