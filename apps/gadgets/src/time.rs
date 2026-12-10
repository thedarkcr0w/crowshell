//! Clocks of type and lines, in fourteen designs. All of them are sheets ([`Sheet`]), but the
//! flip clock, whose cards move, and the sky, whose colors are the hour's.

use core::f32::consts::TAU;
use std::time::Instant;

use crow_render::{Align, Canvas, Color, Face, Paint, Rect};
use crow_theme::FONT_DISPLAY;
use crow_win32::clock::{self, LocalTime};
use crow_win32::timezone::{self, ZoneClock};

use crate::gadget::{Cx, Gadget, Kit, Look, Seen, black, white};
use crate::options::Control;
use crate::store::Opts;
use crate::style::{
    self, Ink, Pieces, Shade, Sheet, Tone, align_control, arm_clock, cap, face, hours_control,
    look_controls, picture, pieces, row, stack,
};

const T_TICK: usize = 1;
const T_FLIP: usize = 2;
const FLIP_MS: f32 = 520.0;

const LIGHT: &str = "Segoe UI";
const NARROW: &str = "Bahnschrift";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Design {
    Thin,
    Horizon,
    Ghost,
    Tower,
    Words,
    Flip,
    Hands,
    Rings,
    Ruler,
    Dots,
    Neon,
    Progress,
    Dual,
    Sky,
}

impl Design {
    fn read(opts: &Opts) -> Self {
        use Design::*;
        match opts.get("design") {
            Some("horizon") => Horizon,
            Some("ghost") => Ghost,
            Some("tower") => Tower,
            Some("words") => Words,
            Some("flip") => Flip,
            Some("hands") => Hands,
            Some("rings") => Rings,
            Some("ruler") => Ruler,
            Some("dots") => Dots,
            Some("neon") => Neon,
            Some("progress") => Progress,
            Some("dual") => Dual,
            Some("sky") => Sky,
            _ => Thin,
        }
    }

    /// Color, second color and shade when the user picked none.
    fn usual(self) -> (&'static str, &'static str, Shade) {
        match self {
            Design::Neon => ("#ff4fa3", "#3fd8ff", Shade::Glow),
            Design::Flip | Design::Sky => ("white", "accent", Shade::None),
            Design::Dual => ("white", "accent", Shade::Soft),
            _ => ("white", "accent", Shade::Soft),
        }
    }

    /// Whether seconds are shown if the user did not say.
    fn seconds(self) -> bool {
        matches!(self, Design::Rings)
    }
}

/// The time as a gadget shows it.
#[derive(Clone, Copy)]
struct At {
    t: LocalTime,
    /// Hours, minutes and seconds.
    hms: (u16, u16, u16),
}

pub struct Time {
    design: Design,
    opts: Opts,
    ink: Ink,
    seconds: bool,
    sheet: Sheet,
    /// The other place's clock.
    zones: [Option<(ZoneClock, String)>; 2],
    /// The cards before the last change, and when that was.
    cards: [String; 2],
    old: [String; 2],
    flipped: Option<Instant>,
    /// What to show instead of the time now.
    fixed: Option<(u16, u16, u16)>,
}

impl Time {
    pub fn new(kit: &Kit, opts: &Opts) -> Self {
        let mut t = Self {
            design: Design::Thin,
            opts: opts.clone(),
            ink: Ink::read(opts, Design::Thin.usual()),
            seconds: false,
            sheet: Sheet::default(),
            zones: [None, None],
            cards: Default::default(),
            old: Default::default(),
            flipped: None,
            fixed: None,
        };
        t.read(kit, opts);
        t
    }

    fn read(&mut self, kit: &Kit, opts: &Opts) {
        self.design = Design::read(opts);
        self.ink = Ink::read(opts, self.design.usual());
        self.seconds = opts.is_on("seconds", self.design.seconds());
        self.opts = opts.clone();
        for (i, zone) in self.zones.iter_mut().enumerate() {
            let key = opts.get(["zone", "zone2"][i]);
            *zone = key.and_then(|k| {
                let name = opts.get(["city", "city2"][i]).unwrap_or(k);
                Some((ZoneClock::new(k)?, place_name(name)))
            });
        }
        self.compose(kit);
        self.old = self.cards.clone();
    }

    fn at(&self) -> At {
        let t = clock::now();
        At {
            t,
            hms: self.fixed.unwrap_or((t.hour(), t.minute(), t.second())),
        }
    }

    /// Lays out what it says now.
    fn compose(&mut self, kit: &Kit) {
        let at = self.at();
        let p = pieces(&self.opts, at.hms);
        let sheet = match self.design {
            Design::Thin => self.thin(kit, &at, &p),
            Design::Horizon => self.horizon(kit, &at, &p),
            Design::Ghost => self.ghost(kit, &at, &p),
            Design::Tower => self.tower(kit, &at, &p),
            Design::Words => self.words(kit, &at),
            Design::Hands => self.hands(&at),
            Design::Rings => self.rings(kit, &at, &p),
            Design::Ruler => self.ruler(kit, &at),
            Design::Dots => self.dots(kit, &p),
            Design::Neon => self.neon(kit, &at, &p),
            Design::Progress => self.progress(kit, &at),
            Design::Dual => self.dual(kit, &at),
            Design::Flip => {
                self.cards = [p.hour.clone(), p.minute.clone()];
                Sheet::new(2.0 * CARD.0 + 12.0, CARD.1)
            }
            Design::Sky => Sheet::new(SKY.0, SKY.1),
        };
        self.sheet = match self.design {
            Design::Flip | Design::Sky => sheet,
            _ => sheet.fitted(&self.ink),
        };
    }

    /// "10:24", "10:24:07".
    fn time(&self, p: &Pieces, colon: &str) -> String {
        match self.seconds {
            true => format!("{}{colon}{}{colon}{}", p.hour, p.minute, p.second),
            false => format!("{}{colon}{}", p.hour, p.minute),
        }
    }

    fn thin(&self, kit: &Kit, at: &At, p: &Pieces) -> Sheet {
        let o = &self.opts;
        let small = |size, weight| face(o, FONT_DISPLAY, size, weight);
        let day = picture(&at.t, "dddd").to_uppercase();
        let mut date = format!("{} {}", at.t.day(), picture(&at.t, "MMMM yyyy"));
        if !p.half.is_empty() {
            date = format!("{date}   {}", p.half);
        }
        stack(
            kit,
            &[
                row(day, small(17.0, 400).spaced(10.0), Tone::Main(0.95), 0.0),
                row(
                    self.time(p, ":"),
                    face(o, LIGHT, 112.0, 300).spaced(-3.0),
                    Tone::Main(1.0),
                    22.0,
                )
                .room(if self.seconds { "00:00:00" } else { "00:00" }),
                row(date, small(17.0, 400).spaced(1.4), Tone::Main(0.9), 24.0),
            ],
            style::align(o),
        )
    }

    fn horizon(&self, kit: &Kit, at: &At, p: &Pieces) -> Sheet {
        let o = &self.opts;
        let day = picture(&at.t, "dddd").to_uppercase();
        let date = format!(
            "{} {} {}",
            at.t.day(),
            picture(&at.t, "MMMM").to_uppercase(),
            at.t.year()
        );
        let time = match p.half {
            "" => format!("\u{2013}  {}  \u{2013}", self.time(p, ":")),
            half => format!("\u{2013}  {} {half}  \u{2013}", self.time(p, ":")),
        };
        stack(
            kit,
            &[
                row(
                    day,
                    face(o, NARROW, 62.0, 300).spaced(30.0),
                    Tone::Main(1.0),
                    0.0,
                ),
                row(
                    date,
                    face(o, NARROW, 16.0, 350).spaced(6.0),
                    Tone::Main(0.92),
                    28.0,
                ),
                row(
                    time,
                    face(o, NARROW, 16.0, 350).spaced(3.0),
                    Tone::Main(0.92),
                    16.0,
                ),
            ],
            style::align(o),
        )
    }

    fn ghost(&self, kit: &Kit, at: &At, p: &Pieces) -> Sheet {
        let o = &self.opts;
        let day = picture(&at.t, "dddd");
        let big = face(o, LIGHT, 150.0, 900).spaced(-5.0);
        let clock = face(o, FONT_DISPLAY, 66.0, 300).spaced(2.0);
        let Some(l) = kit.line(&day, &big) else {
            return Sheet::new(10.0, 10.0);
        };
        let (w, h) = (
            l.ink.w.ceil(),
            (cap(kit, &big) + l.ink.bottom().max(0.0)).ceil(),
        );
        let mut s = Sheet::new(w, h);
        let base = cap(kit, &big);
        s.text(
            kit,
            &day,
            &big,
            (0.0, base),
            Align::Leading,
            Tone::Main(0.26),
        );
        let y = base / 2.0 + cap(kit, &clock) / 2.0;
        s.text(
            kit,
            &self.time(p, ":"),
            &clock,
            (w / 2.0, y),
            Align::Center,
            Tone::Main(1.0),
        );
        let small = face(o, FONT_DISPLAY, 14.0, 400).spaced(2.0);
        let date = format!("{} {}", at.t.day(), picture(&at.t, "MMMM yyyy"));
        // Between the lines' end and the tail of a "y".
        let y = base + 34.0;
        s.text(
            kit,
            &date,
            &small,
            (w / 2.0, y),
            Align::Center,
            Tone::Main(0.95),
        );
        s.h = h.max(y + 6.0);
        s
    }

    fn tower(&self, kit: &Kit, at: &At, p: &Pieces) -> Sheet {
        let o = &self.opts;
        let f = |weight| face(o, NARROW, 158.0, weight).spaced(-2.0);
        let two = |s: &str| format!("{s:0>2}");
        let mut rows = vec![
            row(two(&p.hour), f(700), Tone::Main(1.0), 0.0).room("00"),
            row(p.minute.clone(), f(300), Tone::Main(1.0), 20.0).room("00"),
        ];
        if self.seconds {
            let f = face(o, NARROW, 60.0, 300);
            rows.push(row(p.second.clone(), f, Tone::Mark(1.0), 20.0).room("00"));
        }
        let date = picture(&at.t, "ddd d MMM").to_uppercase();
        rows.push(row(
            date,
            face(o, NARROW, 16.0, 400).spaced(4.0),
            Tone::Main(0.92),
            22.0,
        ));
        stack(kit, &rows, style::align(o))
    }

    fn words(&self, kit: &Kit, at: &At) -> Sheet {
        let o = &self.opts;
        let said = in_words(at.hms.0, at.hms.1);
        let mut rows = Vec::new();
        for (i, l) in said.iter().enumerate() {
            let last = i + 1 == said.len();
            let (size, weight, tone) = match last {
                true => (64.0, 600, Tone::Main(1.0)),
                false => (64.0, 300, Tone::Main(1.0)),
            };
            let f = face(o, FONT_DISPLAY, size, weight).spaced(-1.0);
            rows.push(row(l.as_str(), f, tone, 26.0));
        }
        let when = match at.hms.0 {
            5..12 => "in the morning",
            12..18 => "in the afternoon",
            18..22 => "in the evening",
            _ => "at night",
        };
        let day = picture(&at.t, "dddd");
        let f = face(o, FONT_DISPLAY, 17.0, 400).spaced(0.6);
        rows.push(row(format!("{when}, {day}"), f, Tone::Main(0.85), 28.0));
        let align = match o.get("align") {
            None => Align::Leading,
            Some("center") => Align::Center,
            _ => style::align(o),
        };
        stack(kit, &rows, align)
    }

    fn hands(&self, at: &At) -> Sheet {
        const R: f32 = 120.0;
        let mut s = Sheet::new(2.0 * R + 8.0, 2.0 * R + 8.0);
        let mid = (s.w / 2.0, s.h / 2.0);
        let point = |a: f32, r: f32| (mid.0 + a.sin() * r, mid.1 - a.cos() * r);
        for i in 0..60 {
            let a = i as f32 / 60.0 * TAU;
            let (len, w, tone) = match i % 5 {
                0 if i % 15 == 0 => (15.0, 3.6, Tone::Main(1.0)),
                0 => (10.0, 2.6, Tone::Main(0.92)),
                _ => (4.0, 1.4, Tone::Main(0.5)),
            };
            s.stroke(vec![point(a, R - 2.0), point(a, R - 2.0 - len)], w, tone);
        }
        let (h, m, sec) = at.hms;
        let (h, m, sec) = (f32::from(h % 12), f32::from(m), f32::from(sec));
        let hour = (h + m / 60.0) / 12.0 * TAU;
        let minute = m / 60.0 * TAU;
        let from = 14.0;
        s.stroke(
            vec![point(hour, from), point(hour, 62.0)],
            8.0,
            Tone::Main(1.0),
        );
        s.stroke(vec![mid, point(hour, from)], 2.4, Tone::Main(1.0));
        s.stroke(
            vec![point(minute, from), point(minute, 98.0)],
            8.0,
            Tone::Main(1.0),
        );
        s.stroke(vec![mid, point(minute, from)], 2.4, Tone::Main(1.0));
        if self.seconds {
            let a = sec / 60.0 * TAU;
            s.stroke(vec![point(a, -22.0), point(a, 108.0)], 1.8, Tone::Mark(1.0));
        }
        s.dot(mid, 5.0, Tone::Mark(1.0));
        s
    }

    fn rings(&self, kit: &Kit, at: &At, p: &Pieces) -> Sheet {
        let o = &self.opts;
        let mut s = Sheet::new(236.0, 236.0);
        let mid = (118.0, 118.0);
        let (h, m, sec) = at.hms;
        let mut list = vec![
            (
                112.0,
                (f32::from(h % 12) + f32::from(m) / 60.0) / 12.0,
                Tone::Main(1.0),
            ),
            (96.0, f32::from(m) / 60.0, Tone::Mark(1.0)),
        ];
        if self.seconds {
            list.push((80.0, f32::from(sec) / 60.0, Tone::Main(0.6)));
        }
        for (r, part, tone) in list {
            s.ring(mid, r, (0.0, 1.0), 8.0, Tone::Main(0.17));
            s.ring(mid, r, (0.0, part.max(0.004)), 8.0, tone);
        }
        let f = face(o, FONT_DISPLAY, 42.0, 350).spaced(-0.5);
        let y = mid.1 + cap(kit, &f) / 2.0 - 6.0;
        let time = format!("{}:{}", p.hour, p.minute);
        s.text(kit, &time, &f, (mid.0, y), Align::Center, Tone::Main(1.0));
        let small = face(o, FONT_DISPLAY, 12.5, 400).spaced(0.4);
        let date = picture(&at.t, "ddd d MMM");
        s.text(
            kit,
            &date,
            &small,
            (mid.0, y + 24.0),
            Align::Center,
            Tone::Main(0.85),
        );
        s
    }

    fn ruler(&self, kit: &Kit, at: &At) -> Sheet {
        let o = &self.opts;
        const W: f32 = 560.0;
        /// Minutes to either side.
        const REACH: f32 = 170.0;
        let mut s = Sheet::new(W, 92.0);
        let (h, m, sec) = at.hms;
        let now = f32::from(h) * 60.0 + f32::from(m) + f32::from(sec) / 60.0;
        let x_of = |minute: f32| W / 2.0 + (minute - now) / REACH * (W / 2.0);
        // Fading out to the sides.
        let seen = |x: f32| (1.0 - ((x - W / 2.0).abs() / (W / 2.0)).powi(2)).max(0.0);
        let top = 34.0;
        let f = face(o, FONT_DISPLAY, 17.0, 400);
        let first = ((now - REACH) / 10.0).ceil() as i32;
        let last = ((now + REACH) / 10.0).floor() as i32;
        for k in first..=last {
            let x = x_of(k as f32 * 10.0);
            let a = seen(x);
            let hour = k.rem_euclid(6) == 0;
            let half = k.rem_euclid(3) == 0;
            let (len, w, b) = match (hour, half) {
                (true, _) => (26.0, 2.0, 1.0),
                (_, true) => (18.0, 1.6, 0.8),
                _ => (11.0, 1.4, 0.6),
            };
            let r = Rect::new(x - w / 2.0, top, w, len);
            s.bar(r, w / 2.0, Tone::Main(a * b));
            if hour {
                let shown = pieces(o, ((k.div_euclid(6)).rem_euclid(24) as u16, 0, 0)).hour;
                s.text(
                    kit,
                    &shown,
                    &f,
                    (x, top + 48.0),
                    Align::Center,
                    Tone::Main(a),
                );
            }
        }
        let r = Rect::new(W / 2.0 - 1.25, top - 12.0, 2.5, 44.0);
        s.bar(r, 1.25, Tone::Mark(1.0));
        let big = face(o, FONT_DISPLAY, 20.0, 600);
        let time = self.time(&pieces(o, at.hms), ":");
        s.text(
            kit,
            &time,
            &big,
            (W / 2.0, 14.0),
            Align::Center,
            Tone::Main(1.0),
        );
        s
    }

    fn dots(&self, kit: &Kit, p: &Pieces) -> Sheet {
        let o = &self.opts;
        let mut all = format!("{:0>2}{}", p.hour, p.minute);
        if self.seconds {
            all.push_str(&p.second);
        }
        const R: f32 = 11.0;
        const STEP: f32 = 34.0;
        let n = all.len();
        let x_of = |i: usize| R + i as f32 * STEP + (i / 2) as f32 * 16.0;
        let labels = o.is_on("digits", true);
        let mut s = Sheet::new(x_of(n - 1) + R, 4.0 * STEP - 12.0);
        let f = face(o, FONT_DISPLAY, 15.0, 400);
        for (i, c) in all.chars().enumerate() {
            let d = c.to_digit(10).unwrap_or(0);
            // The tens of hours, minutes and seconds never need all four.
            let bits = match i {
                0 => 2,
                i if i % 2 == 0 => 3,
                _ => 4,
            };
            for bit in 0..bits {
                let y = s_row(bit, STEP, R);
                let on = d >> bit & 1 == 1;
                let tone = match on {
                    true if i % 2 == 0 => Tone::Mark(1.0),
                    true => Tone::Main(1.0),
                    false => Tone::Main(0.2),
                };
                s.dot((x_of(i), y), R, tone);
            }
            if labels {
                let y = 4.0 * STEP + 12.0;
                let at = (x_of(i), y);
                s.text(kit, &c.to_string(), &f, at, Align::Center, Tone::Main(0.85));
            }
        }
        if labels {
            s.h = 4.0 * STEP + 14.0;
        }
        s
    }

    fn neon(&self, kit: &Kit, at: &At, p: &Pieces) -> Sheet {
        let o = &self.opts;
        const W: f32 = 52.0;
        const H: f32 = 94.0;
        const GAP: f32 = 18.0;
        let hour = p.hour.as_str();
        let n = hour.len() as f32;
        let w = n * (W + GAP) + 2.0 * (W + GAP) + 10.0;
        let mut s = Sheet::new(w, H + 54.0);
        let mut x = 4.0;
        let tube = |s: &mut Sheet, x: f32, d: u32| {
            for line in tubes(d) {
                let at = |(a, b): (f32, f32)| (x + a * W, 4.0 + b * H);
                let line: Vec<(f32, f32)> = line.into_iter().map(at).collect();
                s.stroke(line.clone(), 5.5, Tone::Main(1.0));
                s.stroke(line, 2.0, Tone::Is(Color::rgba(255, 244, 250, 0.95)));
            }
        };
        for c in hour.chars() {
            tube(&mut s, x, c.to_digit(10).unwrap_or(0));
            x += W + GAP;
        }
        for y in [0.34, 0.68] {
            let mid = (x + 1.0, 4.0 + y * H);
            s.dot(mid, 4.4, Tone::Main(1.0));
            s.dot(mid, 2.2, Tone::Is(Color::rgba(255, 244, 250, 0.95)));
        }
        x += GAP + 2.0;
        for c in p.minute.chars() {
            tube(&mut s, x, c.to_digit(10).unwrap_or(0));
            x += W + GAP;
        }
        s.w = x - GAP + 4.0;
        let f = face(o, NARROW, 17.0, 400).spaced(9.0);
        let day = picture(&at.t, "dddd").to_uppercase();
        let mid = (s.w / 2.0, H + 46.0);
        s.text(kit, &day, &f, mid, Align::Center, Tone::Mark(1.0));
        s
    }

    fn progress(&self, kit: &Kit, at: &At) -> Sheet {
        let o = &self.opts;
        let parts = passed(&at.t, at.hms);
        let names = ["Day", "Week", "Month", "Year"];
        if o.get("look") == Some("rings") {
            let mut s = Sheet::new(4.0 * 84.0 - 16.0, 100.0);
            let f = face(o, FONT_DISPLAY, 15.0, 600);
            let small = face(o, FONT_DISPLAY, 12.5, 400);
            for (i, (name, part)) in names.iter().zip(parts).enumerate() {
                let mid = (34.0 + i as f32 * 84.0, 36.0);
                s.ring(mid, 30.0, (0.0, 1.0), 5.0, Tone::Main(0.2));
                let tone = if i == 0 {
                    Tone::Mark(1.0)
                } else {
                    Tone::Main(1.0)
                };
                s.ring(mid, 30.0, (0.0, part.max(0.005)), 5.0, tone);
                let n = format!("{:.0}", part * 100.0);
                s.text(kit, &n, &f, (mid.0, 41.5), Align::Center, Tone::Main(1.0));
                s.text(
                    kit,
                    name,
                    &small,
                    (mid.0, 92.0),
                    Align::Center,
                    Tone::Main(0.88),
                );
            }
            return s;
        }
        const W: f32 = 320.0;
        const STEP: f32 = 38.0;
        let mut s = Sheet::new(W, 4.0 * STEP - 8.0);
        let f = face(o, FONT_DISPLAY, 14.0, 400).spaced(0.3);
        for (i, (name, part)) in names.iter().zip(parts).enumerate() {
            let y = i as f32 * STEP;
            let shown = match i {
                0 => picture(&at.t, "dddd"),
                2 => picture(&at.t, "MMMM"),
                3 => at.t.year().to_string(),
                _ => (*name).to_string(),
            };
            s.text(
                kit,
                &shown,
                &f,
                (0.0, y + 13.0),
                Align::Leading,
                Tone::Main(0.95),
            );
            let n = format!("{:.0} %", (part * 100.0).floor());
            s.text(
                kit,
                &n,
                &f,
                (W, y + 13.0),
                Align::Trailing,
                Tone::Main(0.75),
            );
            let line = Rect::new(0.0, y + 22.0, W, 4.0);
            s.bar(line, 2.0, Tone::Main(0.22));
            let full = Rect {
                w: (W * part).max(4.0),
                ..line
            };
            let tone = if i == 0 {
                Tone::Mark(1.0)
            } else {
                Tone::Main(1.0)
            };
            s.bar(full, 2.0, tone);
        }
        s
    }

    fn dual(&self, kit: &Kit, at: &At) -> Sheet {
        let o = &self.opts;
        const W: f32 = 176.0;
        let mut s = Sheet::new(2.0 * W + 24.0, 92.0);
        let big = face(o, FONT_DISPLAY, 52.0, 300).spaced(-1.0);
        let name = face(o, FONT_DISPLAY, 13.0, 600).spaced(1.6);
        let small = face(o, FONT_DISPLAY, 12.5, 400);
        let sample = self.fixed.is_some();
        let day = |t: &LocalTime| clock::day_number(t.year(), t.month(), t.day());
        for i in 0..2 {
            let (t, title) = match &self.zones[i] {
                Some((z, name)) => (z.now(), name.clone()),
                None if i == 0 => (at.t, "Here".to_string()),
                None => {
                    // Somewhere to begin with.
                    let z = ZoneClock::new(OTHER.0);
                    (z.map_or(at.t, |z| z.now()), OTHER.1.to_string())
                }
            };
            let hms = match (sample, i) {
                (true, 0) => at.hms,
                (true, _) => ((at.hms.0 + 9) % 24, at.hms.1, 0),
                _ => (t.hour(), t.minute(), 0),
            };
            let p = pieces(o, hms);
            let x = i as f32 * (W + 24.0);
            s.text(
                kit,
                &title.to_uppercase(),
                &name,
                (x, 10.0),
                Align::Leading,
                Tone::Mark(1.0),
            );
            let time = format!("{}:{}", p.hour, p.minute);
            let w = s.text(kit, &time, &big, (x, 62.0), Align::Leading, Tone::Main(1.0));
            if !p.half.is_empty() {
                let at = (x + w + 6.0, 62.0);
                s.text(kit, p.half, &small, at, Align::Leading, Tone::Main(0.8));
            }
            let off = day(&t) - day(&at.t);
            let when = match off {
                0 => "Today".to_string(),
                1 => "Tomorrow".to_string(),
                -1 => "Yesterday".to_string(),
                _ => picture(&t, "dddd"),
            };
            let says = format!("{when}, {}", picture(&t, "d MMM"));
            s.text(
                kit,
                &says,
                &small,
                (x, 86.0),
                Align::Leading,
                Tone::Main(0.8),
            );
        }
        s.bar(Rect::new(W + 2.0, 4.0, 1.0, 84.0), 0.5, Tone::Main(0.28));
        s
    }

    fn draw_flip(&self, c: &mut Canvas<'_>, kit: &Kit) {
        let f = face(&self.opts, NARROW, 108.0, 600).spaced(-1.0);
        let p = self.flipped.map_or(1.0, |at| {
            (at.elapsed().as_secs_f32() * 1000.0 / FLIP_MS).min(1.0)
        });
        for i in 0..2 {
            let r = Rect::new(i as f32 * (CARD.0 + 12.0), 0.0, CARD.0, CARD.1);
            let half = r.h / 2.0;
            let mid = r.y + half;
            style::shadow(c, r, 14.0, 22.0, 0.55);
            let (new, old) = (&self.cards[i], &self.old[i]);
            let card = |c: &mut Canvas<'_>, s: &str| self.draw_card(c, kit, &f, r, s);
            let top = Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, half + 1.0);
            let bottom = Rect::new(r.x - 1.0, mid, r.w + 2.0, half + 1.0);
            if new == old || p >= 1.0 {
                card(c, new);
            } else {
                c.clip(top, |c| card(c, new));
                c.clip(bottom, |c| card(c, old));
                // It falls faster and faster, and settles.
                let fall = p * p * (3.0 - 2.0 * p);
                let (s, part) = match fall < 0.5 {
                    true => (old, top),
                    false => (new, bottom),
                };
                let k = (fall * core::f32::consts::PI).cos().abs().max(0.01);
                c.scaled((r.x, mid), (1.0, k), |c| {
                    c.clip(part, |c| {
                        card(c, s);
                        c.fill_rect(part, black(0.28 * (1.0 - k)));
                    })
                });
            }
            // The line they fold at.
            c.fill_rect(Rect::new(r.x, mid - 1.0, r.w, 2.0), black(0.5));
            c.fill_rect(Rect::new(r.x, mid + 1.0, r.w, 1.0), white(0.07));
        }
    }

    fn draw_card(&self, c: &mut Canvas<'_>, kit: &Kit, f: &Face, r: Rect, s: &str) {
        let (a, b) = match self.ink.back {
            style::Back::Light => (
                Color::rgba(255, 255, 255, 1.0),
                Color::rgba(228, 230, 235, 1.0),
            ),
            _ => (Color::rgba(50, 53, 61, 1.0), Color::rgba(26, 28, 33, 1.0)),
        };
        c.fill_round_rect_vgradient(r, 14.0, a, b);
        c.stroke_round_rect(r.inset(0.5, 0.5), 13.5, white(0.09), 1.0);
        if let Some(l) = kit.line(s, f) {
            let y = r.y + (r.h + cap(kit, f)) / 2.0;
            let x = r.x + (r.w - l.width) / 2.0;
            c.line_of_text(&l, x, y, &Paint::Flat(self.ink.color));
        }
    }

    fn draw_sky(&self, c: &mut Canvas<'_>, kit: &Kit) {
        let at = self.at();
        let (h, m, _) = at.hms;
        let hour = f32::from(h) + f32::from(m) / 60.0;
        let r = Rect::new(0.0, 0.0, SKY.0, SKY.1);
        let (a, b) = sky(hour);
        style::shadow(c, r, 22.0, 24.0, 0.45);
        c.fill_round_rect_vgradient(r, 22.0, a, b);
        // The sun's way over the day, the moon's over the night.
        let day = (6.0..19.0).contains(&hour);
        let way = match day {
            true => (hour - 6.0) / 13.0,
            false => ((hour - 19.0).rem_euclid(24.0)) / 11.0,
        };
        let a = (way - 0.5) * core::f32::consts::PI * 0.92;
        // On the right, where the time is not.
        let mid = (
            r.w * 0.76 + a.sin() * (r.w * 0.24 - 34.0),
            r.h + 4.0 - a.cos() * (r.h - 38.0),
        );
        c.clip_round(r, 22.0, |c| {
            if !day {
                for i in 0..26u32 {
                    let x = (i * 37 % 101) as f32 / 101.0 * r.w;
                    let y = 8.0 + (i * 53 % 89) as f32 / 89.0 * (r.h - 40.0);
                    let k = 0.6 + (i % 3) as f32 * 0.35;
                    c.fill_ellipse(x, y, k, k, white(0.55));
                }
            }
            let glow = match day {
                true => Color::rgba(255, 236, 178, 0.55),
                false => Color::rgba(224, 232, 255, 0.28),
            };
            c.fill_circle_radial(mid, 62.0, glow, glow.with_alpha(0.0));
            let disc = match day {
                true => Color::rgba(255, 246, 214, 1.0),
                false => Color::rgba(238, 242, 252, 1.0),
            };
            c.fill_ellipse(mid.0, mid.1, 15.0, 15.0, disc);
            if !day {
                c.fill_ellipse(mid.0 - 4.0, mid.1 - 3.0, 3.0, 3.0, black(0.07));
                c.fill_ellipse(mid.0 + 5.0, mid.1 + 4.0, 4.0, 4.0, black(0.06));
            }
            let hill = |c: &mut Canvas<'_>, y: f32, k: f32, color: Color| {
                let mut v = vec![(0.0, r.h)];
                for i in 0..=40 {
                    let t = i as f32 / 40.0;
                    let up =
                        ((t * k + y) * TAU).sin() * 9.0 + ((t * k * 2.3 + y) * TAU).sin() * 4.0;
                    v.push((t * r.w, r.h - 30.0 * y - 14.0 + up));
                }
                v.push((r.w, r.h));
                c.fill_polygon(&v, color);
            };
            hill(c, 0.86, 0.9, black(0.13));
            hill(c, 0.34, 1.2, black(0.18));
        });
        c.stroke_round_rect(r.inset(0.5, 0.5), 21.5, white(0.16), 1.0);
        let p = pieces(&self.opts, at.hms);
        let big = face(&self.opts, FONT_DISPLAY, 66.0, 300).spaced(-1.5);
        let small = face(&self.opts, FONT_DISPLAY, 15.0, 600);
        let flat = |a: f32| Paint::Flat(self.ink.color.with_alpha(a));
        let says = format!("{}, {}", picture(&at.t, "dddd"), picture(&at.t, "d MMMM"));
        let time = format!("{}:{}", p.hour, p.minute);
        let y = 84.0;
        let (Some(t), Some(l)) = (kit.line(&time, &big), kit.line(&says, &small)) else {
            return;
        };
        let x = 26.0;
        c.soft(12.0, (0.0, 1.0), black(0.32), |c| {
            c.line_of_text(&t, x - t.ink.x, y, &Paint::Flat(white(1.0)));
            c.line_of_text(&l, x, y + 30.0, &Paint::Flat(white(1.0)));
        });
        c.line_of_text(&t, x - t.ink.x, y, &flat(1.0));
        c.line_of_text(&l, x, y + 30.0, &flat(0.92));
    }

    fn arm(&self, cx: &mut Cx<'_>) {
        let seconds = self.seconds && !matches!(self.design, Design::Flip | Design::Sky);
        arm_clock(cx, T_TICK, seconds);
    }
}

/// A flip clock's card, and the sky's.
const CARD: (f32, f32) = (136.0, 140.0);
const SKY: (f32, f32) = (330.0, 158.0);
/// The second place, until the user picks one.
const OTHER: (&str, &str) = ("Tokyo Standard Time", "Tokyo");

/// "(UTC+01:00) Belgrade, Bratislava, Budapest": "Belgrade".
fn place_name(s: &str) -> String {
    let s = s.split_once(") ").map_or(s, |(_, s)| s);
    s.split([',', '(']).next().unwrap_or(s).trim().to_string()
}

/// The time zones to choose from.
fn zones() -> Vec<(String, String)> {
    let mut v = vec![(String::new(), "This PC's time".to_string())];
    v.extend(timezone::zones().into_iter().map(|z| (z.key, z.display)));
    v
}

/// Where the dot for a bit is.
fn s_row(bit: u32, step: f32, r: f32) -> f32 {
    r + (3 - bit) as f32 * step
}

/// How much of the day, the week, the month and the year is over.
fn passed(t: &LocalTime, (h, m, s): (u16, u16, u16)) -> [f32; 4] {
    let day = (f32::from(h) * 3600.0 + f32::from(m) * 60.0 + f32::from(s)) / 86_400.0;
    let (y, mo, d) = (t.year(), t.month(), t.day());
    let first = clock::first_day_of_week();
    let weekday = (clock::weekday(y, mo, d) + 7 - first) % 7;
    let begin = clock::day_number(y, 1, 1);
    let year = (clock::day_number(y + 1, 1, 1) - begin) as f32;
    [
        day,
        (weekday as f32 + day) / 7.0,
        (f32::from(d - 1) + day) / f32::from(clock::days_in_month(y, mo)),
        ((clock::day_number(y, mo, d) - begin) as f32 + day) / year,
    ]
}

/// "twenty past", "nine".
fn in_words(h: u16, m: u16) -> Vec<String> {
    const HOURS: [&str; 12] = [
        "twelve", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "eleven",
    ];
    // To the nearest five minutes.
    let five = (m + 2) / 5;
    let name = |h: u16| match h % 24 {
        0 => "midnight",
        12 => "noon",
        h => HOURS[(h % 12) as usize],
    };
    let (first, hour) = match five {
        0 | 12 => {
            let h = if five == 12 { h + 1 } else { h };
            return match h % 12 {
                0 => vec![name(h).to_string()],
                _ => vec![name(h).to_string(), "o\u{2019}clock".to_string()],
            };
        }
        1 => ("five past", h),
        2 => ("ten past", h),
        3 => ("quarter past", h),
        4 => ("twenty past", h),
        5 => ("twenty-five past", h),
        6 => ("half past", h),
        7 => ("twenty-five to", h + 1),
        8 => ("twenty to", h + 1),
        9 => ("quarter to", h + 1),
        10 => ("ten to", h + 1),
        _ => ("five to", h + 1),
    };
    vec![first.to_string(), name(hour).to_string()]
}

/// The colors of the sky at an hour, above and at the horizon.
fn sky(hour: f32) -> (Color, Color) {
    type Rgb = (f32, f32, f32);
    const TIMES: [(f32, Rgb, Rgb); 9] = [
        (0.0, (14.0, 18.0, 46.0), (38.0, 48.0, 96.0)),
        (4.5, (22.0, 28.0, 70.0), (74.0, 70.0, 128.0)),
        (6.5, (74.0, 92.0, 158.0), (246.0, 166.0, 132.0)),
        (9.0, (62.0, 134.0, 214.0), (168.0, 208.0, 238.0)),
        (13.0, (36.0, 112.0, 208.0), (124.0, 188.0, 240.0)),
        (16.5, (52.0, 112.0, 194.0), (230.0, 188.0, 148.0)),
        (18.5, (66.0, 58.0, 138.0), (244.0, 122.0, 92.0)),
        (20.5, (30.0, 32.0, 84.0), (104.0, 72.0, 138.0)),
        (24.0, (14.0, 18.0, 46.0), (38.0, 48.0, 96.0)),
    ];
    let hour = hour.clamp(0.0, 23.999);
    let i = TIMES.iter().rposition(|t| t.0 <= hour).unwrap_or(0).min(7);
    let (a, b) = (&TIMES[i], &TIMES[i + 1]);
    let t = (hour - a.0) / (b.0 - a.0);
    let mix = |p: Rgb, q: Rgb| {
        let k = |x: f32, y: f32| (x + (y - x) * t) as u8;
        Color::rgba(k(p.0, q.0), k(p.1, q.1), k(p.2, q.2), 1.0)
    };
    (mix(a.1, b.1), mix(a.2, b.2))
}

/// The tubes of a neon digit, in a box 1 wide and 1 high.
fn tubes(d: u32) -> Vec<Vec<(f32, f32)>> {
    /// A digit's height in its widths.
    const K: f32 = 94.0 / 52.0;
    // Along an ellipse that is round in the end: angles in turns, 0 up, clockwise.
    let arc = |cx: f32, cy: f32, rx: f32, ry: f32, from: f32, to: f32| -> Vec<(f32, f32)> {
        let n = ((to - from).abs() * 48.0).ceil().max(4.0) as usize;
        (0..=n)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / n as f32) * TAU;
                (cx + a.sin() * rx, cy - a.cos() * ry)
            })
            .collect()
    };
    let r = 0.46;
    let h = r / K;
    let join = |parts: Vec<Vec<(f32, f32)>>| parts.concat();
    match d {
        0 => {
            let mut v = join(vec![
                arc(0.5, h + 0.02, r, h, -0.25, 0.25),
                arc(0.5, 0.98 - h, r, h, 0.25, 0.75),
            ]);
            v.push(v[0]);
            vec![v]
        }
        1 => vec![vec![(0.24, 0.2), (0.58, 0.02), (0.58, 0.98)]],
        2 => vec![join(vec![
            arc(0.5, h + 0.02, r, h, -0.22, 0.30),
            vec![(0.86, 0.46), (0.06, 0.98), (0.96, 0.98)],
        ])],
        3 => {
            let (q, k) = (0.42, 0.42 / K);
            vec![join(vec![
                arc(0.5, k + 0.02, q, k, -0.2, 0.46),
                arc(0.5, 0.98 - 0.46 / K, 0.46, 0.46 / K, 0.04, 0.70),
            ])]
        }
        4 => vec![vec![(0.72, 0.98), (0.72, 0.02), (0.04, 0.68), (0.96, 0.68)]],
        5 => vec![join(vec![
            vec![(0.88, 0.02), (0.16, 0.02), (0.10, 0.43)],
            arc(0.5, 0.98 - 0.30, r, 0.30, -0.14, 0.70),
        ])],
        6 => {
            let mut v = vec![(0.74, 0.02), (0.30, 0.34)];
            v.extend(arc(0.5, 0.98 - 0.31, r, 0.31, -0.17, 0.83));
            vec![v]
        }
        7 => vec![vec![(0.04, 0.02), (0.96, 0.02), (0.36, 0.98)]],
        8 => {
            let (q, k) = (0.40, 0.225);
            let mut up = arc(0.5, k + 0.02, q, k, 0.5, 1.5);
            up.extend(arc(0.5, 0.98 - 0.265, r, 0.265, 0.0, 1.0));
            vec![up]
        }
        _ => {
            let mut v = vec![(0.26, 0.98), (0.70, 0.66)];
            v.extend(arc(0.5, 0.33, r, 0.31, 0.33, 1.33));
            vec![v]
        }
    }
}

impl Gadget for Time {
    fn size(&self) -> (f32, f32) {
        self.sheet.size()
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, _look: Look) {
        match self.design {
            Design::Flip => self.draw_flip(c, kit),
            Design::Sky => self.draw_sky(c, kit),
            _ => self.sheet.draw(c, &self.ink),
        }
    }

    fn solid(&self) -> bool {
        true
    }

    fn ink(&mut self) -> Option<&mut Ink> {
        (!matches!(self.design, Design::Flip | Design::Sky)).then_some(&mut self.ink)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.arm(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, id: usize) {
        if id == T_FLIP {
            let over = self
                .flipped
                .is_none_or(|at| at.elapsed().as_secs_f32() * 1000.0 >= FLIP_MS);
            if over {
                cx.win.kill_timer(T_FLIP);
                self.flipped = None;
                self.old = self.cards.clone();
            }
            cx.redraw = true;
            return;
        }
        cx.win.kill_timer(T_TICK);
        self.arm(cx);
        if cx.is_paused() {
            return;
        }
        let before = self.cards.clone();
        self.compose(cx.kit);
        cx.redraw = true;
        if self.design == Design::Flip && before != self.cards {
            if crow_win32::access::animations() && cx.seen() == Seen::Yes {
                self.old = before;
                self.flipped = Some(Instant::now());
                cx.win.set_timer(T_FLIP, 15);
            } else {
                self.old = self.cards.clone();
            }
        }
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.timer(cx, T_TICK);
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        let d = self.design;
        let u = d.usual();
        let mut v = Vec::new();
        if !matches!(d, Design::Words | Design::Hands | Design::Progress) {
            v.push(hours_control());
        }
        if !matches!(d, Design::Hands | Design::Progress | Design::Words) {
            v.push(Control::switch(
                "zero",
                "Two digits for hours",
                style::windows_24h(),
            ));
        }
        if !matches!(
            d,
            Design::Words
                | Design::Progress
                | Design::Dual
                | Design::Sky
                | Design::Flip
                | Design::Neon
        ) {
            v.push(Control::switch("seconds", "Seconds", d.seconds()));
        }
        if matches!(d, Design::Thin | Design::Horizon | Design::Tower) {
            v.push(align_control());
        }
        if d == Design::Words {
            v.push(Control::choice(
                "align",
                "Text",
                &[("", "Left"), ("center", "Center"), ("right", "Right")],
            ));
        }
        if d == Design::Dots {
            v.push(Control::switch("digits", "Digits below", true));
        }
        if d == Design::Progress {
            v.push(Control::choice(
                "look",
                "Shown as",
                &[("", "Bars"), ("rings", "Rings")],
            ));
        }
        if d == Design::Dual {
            let of = |key, label, name| Control::List {
                key,
                label,
                list: zones,
                name,
            };
            v.push(of("zone", "First place", "city"));
            v.push(of("zone2", "Second place", "city2"));
        }
        v.extend(look_controls((u.0, u.1), d != Design::Hands));
        v
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        let opts = cx.opts.clone();
        self.read(cx.kit, &opts);
        self.arm(cx);
        cx.redraw = true;
    }

    fn show_sample(&mut self, kit: &Kit) {
        self.fixed = Some((10, 24, 36));
        self.compose(kit);
        self.old = self.cards.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_said() {
        let said = |h, m| in_words(h, m).join(" ");
        assert_eq!(said(9, 20), "twenty past nine");
        assert_eq!(said(9, 33), "twenty-five to ten");
        assert_eq!(said(9, 58), "ten o\u{2019}clock");
        assert_eq!(said(23, 59), "midnight");
        assert_eq!(said(11, 45), "quarter to noon");
        assert_eq!(said(0, 1), "midnight");
        assert_eq!(said(13, 2), "one o\u{2019}clock");
    }

    #[test]
    fn the_day_goes_by() {
        // Thursday 10 December 2026, noon.
        let t = clock::date(2026, 12, 10);
        let [day, week, month, year] = passed(&t, (12, 0, 0));
        assert_eq!(day, 0.5);
        assert!(week > 0.4 && week < 0.8, "{week}"); // weeks begin where the user says
        assert!((month - 9.5 / 31.0).abs() < 1e-4);
        assert!((year - 343.5 / 365.0).abs() < 1e-4);
    }

    #[test]
    fn the_sky_goes_round() {
        let (a, b) = (sky(0.0), sky(23.99));
        assert!((a.0.b - b.0.b).abs() < 0.02);
        assert!(sky(12.0).0.b > sky(1.0).0.b);
    }

    #[test]
    fn tubes_stay_in_their_box() {
        for d in 0..10 {
            for (x, y) in tubes(d).concat() {
                assert!(
                    (-0.02..=1.02).contains(&x) && (-0.02..=1.02).contains(&y),
                    "{d}"
                );
            }
        }
    }

    #[test]
    fn every_design_is_laid_out() {
        let kit = Kit::new().unwrap();
        for d in crate::designs::of_kind(crate::gadget::Kind::Time) {
            let (w, h) = d.sample(&kit).size();
            assert!(
                (60.0..900.0).contains(&w) && (40.0..500.0).contains(&h),
                "{}",
                d.name
            );
        }
    }
}
