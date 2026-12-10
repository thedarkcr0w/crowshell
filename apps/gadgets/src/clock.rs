//! The clock: eight faces, a second hand if wanted, and the time anywhere in the world.

use core::f32::consts::TAU;

use crow_render::{Canvas, Color, Rect};
use crow_theme::ACCENT;
use crow_ui::menu::Entry;
use crow_win32::clock::{self, LocalTime};
use crow_win32::timezone::{self, ZoneClock};

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Kit, Look, Seen, Type, black, card, choice, submenu, white,
};
use crate::store::Opts;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Face {
    Classic,
    Glass,
    Roman,
    Station,
    Night,
    Sunset,
    Bare,
    Digital,
}

const FACES: [(Face, &str, &str); 8] = [
    (Face::Classic, "classic", "Classic"),
    (Face::Glass, "glass", "Glass"),
    (Face::Roman, "roman", "Roman"),
    (Face::Station, "station", "Station"),
    (Face::Night, "night", "Night"),
    (Face::Sunset, "sunset", "Sunset"),
    (Face::Bare, "bare", "Hands only"),
    (Face::Digital, "digital", "Digital"),
];

/// The second hand.
const M_SECONDS: usize = FIRST_ID + 20;
const M_HERE: usize = FIRST_ID + 21;
const M_ZONE: usize = FIRST_ID + 100;
/// Time zones in one menu.
const ZONES: usize = 20;

const T_TICK: usize = 1;
/// How often it looks whether it can be seen again, while it cannot.
const COVERED_MS: u32 = 10_000;

const SIZE: f32 = 136.0;
const R: f32 = 64.0;
const MID: (f32, f32) = (SIZE / 2.0, SIZE / 2.0);

pub struct Clock {
    face: Face,
    seconds: bool,
    /// Another place's time, and what it is called.
    zone: Option<(ZoneClock, String)>,
    /// What to show instead of the time now.
    fixed: Option<(u16, u16, u16)>,
}

/// "(UTC+01:00) Belgrade, Bratislava, Budapest": "Belgrade".
fn city(display: &str) -> String {
    let s = display.split_once(") ").map_or(display, |(_, s)| s);
    s.split([',', '(']).next().unwrap_or(s).trim().to_string()
}

fn point(angle: f32, r: f32) -> (f32, f32) {
    (MID.0 + angle.sin() * r, MID.1 - angle.cos() * r)
}

/// A hand: from `tail` behind the middle to `len`, `w0` wide there and `w1` at the tip.
fn hand(c: &mut Canvas<'_>, angle: f32, long: (f32, f32), wide: (f32, f32), color: Color) {
    hand_at(c, MID, angle, long, wide, color);
}

fn hand_at(
    c: &mut Canvas<'_>,
    mid: (f32, f32),
    angle: f32,
    (tail, len): (f32, f32),
    (w0, w1): (f32, f32),
    color: Color,
) {
    let (s, k) = angle.sin_cos();
    let at = |along: f32, side: f32| (mid.0 + s * along + k * side, mid.1 - k * along + s * side);
    c.fill_polygon(
        &[at(-tail, -w0), at(len, -w1), at(len, w1), at(-tail, w0)],
        color,
    );
}

fn disc(c: &mut Canvas<'_>, r: f32, top: Color, bottom: Color) {
    let b = Rect::new(MID.0 - r, MID.1 - r, 2.0 * r, 2.0 * r);
    c.fill_round_rect_vgradient(b, r, top, bottom);
}

/// The angles of the hour, minute and second hands.
fn angles((h, m, s): (u16, u16, u16)) -> (f32, f32, f32) {
    let (h, m, s) = (f32::from(h % 12), f32::from(m), f32::from(s));
    (
        (h + m / 60.0) / 12.0 * TAU,
        (m + s / 60.0) / 60.0 * TAU,
        s / 60.0 * TAU,
    )
}

impl Clock {
    pub fn new(opts: &Opts) -> Self {
        let mut c = Self {
            face: Face::Classic,
            seconds: false,
            zone: None,
            fixed: None,
        };
        c.read(opts);
        c
    }

    fn read(&mut self, opts: &Opts) {
        let face = opts.get("face").unwrap_or_default();
        self.face = FACES
            .iter()
            .find(|f| f.1 == face)
            .map_or(Face::Classic, |f| f.0);
        self.seconds = opts.is_on("seconds", false);
        self.zone = opts.get("zone").and_then(|key| {
            let name = opts.get("city").unwrap_or(key).to_string();
            Some((ZoneClock::new(key)?, name))
        });
    }

    fn now(&self) -> LocalTime {
        self.zone.as_ref().map_or_else(clock::now, |(z, _)| z.now())
    }

    /// Draws the next time at the next second, or minute.
    fn arm(&self, cx: &mut Cx<'_>) {
        if !self.seconds {
            cx.set_paused(false);
            if !cx.shared.display_on.get() {
                return cx.win.kill_timer(T_TICK); // until it is on again
            }
            let ms = clock::now().ms_until_next_minute() + 20;
            cx.win.set_timer(T_TICK, ms);
            return;
        }
        let seen = cx.seen();
        cx.set_paused(seen != Seen::Yes);
        match seen {
            Seen::Yes => {
                let ms = 1000 - u32::from(clock::now().millisecond());
                cx.win.set_timer(T_TICK, ms + 5);
            }
            Seen::Covered => cx.win.set_timer(T_TICK, COVERED_MS),
            Seen::Off => cx.win.kill_timer(T_TICK),
        }
    }

    /// The other place's name, with the day when it is not today there.
    fn caption(&self) -> Option<String> {
        let (z, name) = self.zone.as_ref()?;
        let (here, there) = (clock::now(), z.now());
        let day = |t: &LocalTime| (t.year(), t.month(), t.day());
        Some(match day(&there).cmp(&day(&here)) {
            core::cmp::Ordering::Equal => name.clone(),
            core::cmp::Ordering::Less => format!("{name}, yesterday"),
            core::cmp::Ordering::Greater => format!("{name}, tomorrow"),
        })
    }

    fn draw_ticks(
        &self,
        c: &mut Canvas<'_>,
        hours: (f32, f32),
        minutes: Option<f32>,
        color: Color,
    ) {
        for i in 0..60 {
            let a = i as f32 / 60.0 * TAU;
            if i % 5 == 0 {
                let (len, w) = hours;
                c.line(point(a, R - 5.0), point(a, R - 5.0 - len), color, w);
            } else if let Some(len) = minutes {
                let faint = color.with_alpha(color.a * 0.6);
                c.line(point(a, R - 5.0), point(a, R - 5.0 - len), faint, 1.0);
            }
        }
    }

    fn draw_numbers(
        &self,
        c: &mut Canvas<'_>,
        kit: &Kit,
        t: Type,
        r: f32,
        color: Color,
        names: &[(u32, &str)],
    ) {
        for (n, name) in names {
            let (x, y) = point(*n as f32 / 12.0 * TAU, r);
            kit.text(c, name, t, Rect::new(x - 15.0, y - 10.0, 30.0, 20.0), color);
        }
    }

    fn draw_caption(&self, c: &mut Canvas<'_>, kit: &Kit, color: Color) {
        if let Some(name) = self.caption() {
            let t = Type::text(9.5).center();
            kit.text(c, &name, t, Rect::new(24.0, 86.0, SIZE - 48.0, 14.0), color);
        }
    }

    /// The hands, with their shadow under them.
    fn draw_hands(&self, c: &mut Canvas<'_>, time: (u16, u16, u16), color: Color, wide: f32) {
        let (h, m, _) = angles(time);
        for (by, color) in [((1.0, 1.8), black(0.28)), ((0.0, 0.0), color)] {
            let mid = (MID.0 + by.0, MID.1 + by.1);
            hand_at(c, mid, h, (9.0, 34.0), (2.8 * wide, 2.0 * wide), color);
            hand_at(c, mid, m, (10.0, 50.0), (2.2 * wide, 1.4 * wide), color);
        }
        c.fill_ellipse(MID.0, MID.1, 4.0 * wide, 4.0 * wide, color);
    }

    fn draw_second(&self, c: &mut Canvas<'_>, time: (u16, u16, u16), color: Color) {
        if !self.seconds {
            return;
        }
        let (_, _, s) = angles(time);
        hand(c, s, (14.0, 53.0), (0.9, 0.7), color);
        c.fill_ellipse(MID.0, MID.1, 2.6, 2.6, color);
    }

    fn draw_dial(&self, c: &mut Canvas<'_>, kit: &Kit, time: (u16, u16, u16)) {
        let whole = Rect::new(MID.0 - R, MID.1 - R, 2.0 * R, 2.0 * R);
        let rgb = |r, g, b| Color::rgba(r, g, b, 1.0);
        if self.face != Face::Bare {
            c.shadow(whole, R, 3.0, 12.0, black(0.4));
        }
        match self.face {
            Face::Classic => {
                disc(c, R, rgb(245, 247, 250), rgb(128, 136, 146));
                disc(c, R - 3.0, rgb(150, 158, 168), rgb(238, 241, 245));
                disc(c, R - 4.0, rgb(255, 255, 255), rgb(226, 231, 238));
                c.fill_ellipse(MID.0, MID.1 - 25.0, R * 0.80, R * 0.52, white(0.5));
                self.draw_ticks(c, (6.0, 2.0), Some(3.0), rgb(60, 66, 76));
                let t = Type::display(15.0).semibold().center();
                let names = [(12, "12"), (3, "3"), (6, "6"), (9, "9")];
                self.draw_numbers(c, kit, t, R - 20.0, rgb(52, 58, 68), &names);
                self.draw_caption(c, kit, rgb(96, 104, 116));
                self.draw_hands(c, time, rgb(34, 38, 46), 1.0);
                self.draw_second(c, time, rgb(214, 48, 40));
            }
            Face::Glass => {
                c.panel(whole, R, Color::rgba(26, 28, 34, 0.80));
                c.stroke_ellipse(MID.0, MID.1, R - 0.75, R - 0.75, white(0.30), 1.5);
                self.draw_ticks(c, (8.0, 2.0), None, white(0.85));
                self.draw_caption(c, kit, white(0.7));
                self.draw_hands(c, time, white(1.0), 1.0);
                self.draw_second(c, time, ACCENT);
            }
            Face::Roman => {
                disc(c, R, rgb(196, 160, 96), rgb(112, 84, 42));
                disc(c, R - 3.0, rgb(120, 92, 50), rgb(206, 174, 116));
                disc(c, R - 5.0, rgb(252, 247, 233), rgb(238, 226, 198));
                let ink = rgb(62, 46, 26);
                let t = Type::of("Georgia", 11.5).bold().center();
                const NAMES: [(u32, &str); 12] = [
                    (12, "XII"),
                    (1, "I"),
                    (2, "II"),
                    (3, "III"),
                    (4, "IIII"),
                    (5, "V"),
                    (6, "VI"),
                    (7, "VII"),
                    (8, "VIII"),
                    (9, "IX"),
                    (10, "X"),
                    (11, "XI"),
                ];
                self.draw_numbers(c, kit, t, R - 15.0, ink, &NAMES);
                c.stroke_ellipse(MID.0, MID.1, R - 25.0, R - 25.0, ink.with_alpha(0.25), 1.0);
                self.draw_caption(c, kit, ink.with_alpha(0.8));
                self.draw_hands(c, time, ink, 0.75);
                self.draw_second(c, time, rgb(150, 40, 30));
            }
            Face::Station => {
                disc(c, R, rgb(70, 76, 84), rgb(20, 22, 26));
                disc(c, R - 3.5, rgb(255, 255, 255), rgb(240, 241, 243));
                let ink = rgb(18, 18, 20);
                for i in 0..60 {
                    let a = i as f32 / 60.0 * TAU;
                    let (len, w) = if i % 5 == 0 { (13.0, 4.0) } else { (4.5, 1.5) };
                    c.line(point(a, R - 6.0), point(a, R - 6.0 - len), ink, w);
                }
                self.draw_caption(c, kit, rgb(90, 90, 96));
                let (h, m, s) = angles(time);
                hand(c, h, (12.0, 36.0), (3.6, 3.0), ink);
                hand(c, m, (12.0, 53.0), (2.9, 2.3), ink);
                if self.seconds {
                    let red = rgb(228, 28, 36);
                    hand(c, s, (16.0, 40.0), (1.1, 0.9), red);
                    let (x, y) = point(s, 38.0);
                    c.fill_ellipse(x, y, 5.6, 5.6, red);
                    c.fill_ellipse(MID.0, MID.1, 2.4, 2.4, red);
                }
            }
            Face::Night => {
                disc(c, R, rgb(64, 68, 76), rgb(14, 15, 18));
                disc(c, R - 3.0, rgb(8, 9, 12), rgb(26, 28, 34));
                let glow = rgb(140, 255, 196);
                self.draw_ticks(c, (3.0, 1.5), Some(2.0), white(0.55));
                for i in 0..12 {
                    let a = i as f32 / 12.0 * TAU;
                    let (x, y) = point(a, R - 13.0);
                    let r = if i % 3 == 0 { 3.4 } else { 2.4 };
                    c.fill_ellipse(x, y, r + 1.6, r + 1.6, glow.with_alpha(0.18));
                    c.fill_ellipse(x, y, r, r, glow);
                }
                self.draw_caption(c, kit, glow.with_alpha(0.7));
                let (h, m, _) = angles(time);
                for (w, color) in [(1.9, glow.with_alpha(0.22)), (1.0, glow)] {
                    hand(c, h, (4.0, 32.0), (2.6 * w, 1.8 * w), color);
                    hand(c, m, (4.0, 46.0), (2.0 * w, 1.3 * w), color);
                }
                c.fill_ellipse(MID.0, MID.1, 4.0, 4.0, glow);
                self.draw_second(c, time, rgb(255, 120, 60));
            }
            Face::Sunset => {
                disc(c, R, rgb(72, 52, 140), rgb(255, 138, 76));
                c.stroke_ellipse(MID.0, MID.1, R - 0.75, R - 0.75, white(0.35), 1.5);
                for i in 0..12 {
                    let (x, y) = point(i as f32 / 12.0 * TAU, R - 11.0);
                    let r = if i % 3 == 0 { 2.4 } else { 1.4 };
                    c.fill_ellipse(x, y, r, r, white(0.9));
                }
                self.draw_caption(c, kit, white(0.85));
                self.draw_hands(c, time, white(1.0), 0.9);
                self.draw_second(c, time, rgb(255, 222, 120));
            }
            Face::Bare => {
                for (d, color) in [(1.2, black(0.35)), (0.0, white(0.95))] {
                    for i in 0..12 {
                        let (x, y) = point(i as f32 / 12.0 * TAU, R - 6.0);
                        let r = if i % 3 == 0 { 3.2 } else { 1.9 };
                        c.fill_ellipse(x, y + d, r, r, color);
                    }
                }
                self.draw_caption(c, kit, white(0.9));
                self.draw_hands(c, time, white(1.0), 1.15);
                self.draw_second(c, time, rgb(255, 92, 80));
            }
            Face::Digital => {}
        }
    }

    fn draw_digital(&self, c: &mut Canvas<'_>, kit: &Kit, t: &LocalTime) {
        let (w, h) = self.size();
        card(c, Rect::new(0.0, 0.0, w, h), 16.0);
        let time = String::from_utf16_lossy(&t.time_short());
        // "2:05 PM": the half of the day goes small behind it.
        let (digits, half) = match time.split_once([' ', '\u{202F}', '\u{A0}']) {
            Some((d, h)) => (d.to_string(), h.to_string()),
            None => (time, String::new()),
        };
        let small = match (self.seconds, half.is_empty()) {
            (true, true) => format!("{:02}", t.second()),
            (true, false) => format!("{:02} {half}", t.second()),
            (false, _) => half,
        };
        let big = Type::display(44.0).semibold();
        let dw = kit.measure(&digits, big);
        let sw = if small.is_empty() {
            0.0
        } else {
            kit.measure(&small, Type::text(13.0)) + 6.0
        };
        let x = (w - dw - sw) / 2.0;
        kit.text(
            c,
            &digits,
            big,
            Rect::new(x, 8.0, dw + 4.0, 52.0),
            white(0.97),
        );
        let at = Rect::new(x + dw + 5.0, 34.0, sw + 8.0, 18.0);
        kit.text(c, &small, Type::text(13.0), at, white(0.7));
        let date = self.caption().unwrap_or_else(|| {
            let day = String::from_utf16_lossy(&t.date_picture("dddd"));
            format!("{day}, {}", String::from_utf16_lossy(&t.month_day()))
        });
        let at = Rect::new(10.0, 62.0, w - 20.0, 20.0);
        kit.text(c, &date, Type::text(12.0).center(), at, white(0.72));
    }
}

impl Gadget for Clock {
    fn size(&self) -> (f32, f32) {
        match self.face {
            Face::Digital => (200.0, 94.0),
            _ => (SIZE, SIZE),
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, _look: Look) {
        let now = self.now();
        let time = self
            .fixed
            .unwrap_or((now.hour(), now.minute(), now.second()));
        if self.face == Face::Digital {
            self.draw_digital(c, kit, &now);
        } else {
            self.draw_dial(c, kit, time);
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.arm(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        cx.win.kill_timer(T_TICK);
        self.arm(cx);
        cx.redraw = !cx.is_paused();
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.timer(cx, T_TICK);
    }

    fn settings(&self, opts: &Opts) -> Vec<Entry> {
        let faces = FACES
            .iter()
            .enumerate()
            .map(|(i, f)| choice(FIRST_ID + i, f.2, f.0 == self.face))
            .collect();
        let zone = opts.get("zone");
        let all = timezone::zones();
        let mut places = vec![choice(M_HERE, "This PC's time", zone.is_none())];
        for (k, part) in all.chunks(ZONES).enumerate() {
            // "(UTC+01:00) ..." to "UTC+01:00".
            let utc = |z: &timezone::Zone| {
                let s = z.display.trim_start_matches('(');
                s.split(')').next().unwrap_or(s).to_string()
            };
            let (a, b) = (utc(&part[0]), utc(&part[part.len() - 1]));
            let label = if a == b { a } else { format!("{a} to {b}") };
            let entries = part
                .iter()
                .enumerate()
                .map(|(i, z)| {
                    let id = M_ZONE + k * ZONES + i;
                    choice(id, &z.display, zone == Some(&z.key))
                })
                .collect();
            places.push(submenu('\u{E774}', &label, entries));
        }
        vec![
            submenu('\u{E823}', "Face", faces),
            submenu('\u{E774}', "Time zone", places),
            choice(M_SECONDS, "Second hand", self.seconds),
        ]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        match id {
            M_SECONDS => cx.opts.set_on("seconds", !self.seconds),
            M_HERE => {
                cx.opts.remove("zone");
                cx.opts.remove("city");
            }
            id if id >= M_ZONE => {
                let all = timezone::zones();
                let Some(z) = all.get(id - M_ZONE) else {
                    return;
                };
                cx.opts.set("zone", &z.key);
                cx.opts.set("city", city(&z.display));
            }
            id => {
                let Some(f) = FACES.get(id - FIRST_ID) else {
                    return;
                };
                cx.opts.set("face", f.1);
            }
        }
        self.read(cx.opts);
        cx.save = true;
        self.arm(cx);
        cx.redraw = true;
    }

    fn show_sample(&mut self, _kit: &Kit) {
        self.fixed = Some((10, 9, 36));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_places() {
        assert_eq!(
            city("(UTC+01:00) Belgrade, Bratislava, Budapest"),
            "Belgrade"
        );
        assert_eq!(
            city("(UTC-05:00) Eastern Time (US & Canada)"),
            "Eastern Time"
        );
        assert_eq!(
            city("(UTC) Coordinated Universal Time"),
            "Coordinated Universal Time"
        );
    }

    #[test]
    fn hands_point_right() {
        let (h, m, s) = angles((15, 30, 45));
        assert!((h / TAU - 3.5 / 12.0).abs() < 1e-5);
        assert!((m / TAU - 30.75 / 60.0).abs() < 1e-5);
        assert!((s / TAU - 0.75).abs() < 1e-5);
    }
}
