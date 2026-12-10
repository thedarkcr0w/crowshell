//! The calendar: a day sheet, and behind it the month. A click turns it over.

use crow_render::{Canvas, Color, Rect};
use crow_win32::clock;

use crate::gadget::{Cx, Gadget, Grab, Kit, Look, Type, black, white};
use crate::store::Opts;

const W: f32 = 148.0;
const H: f32 = 156.0;
const HEAD: f32 = 34.0;
const CELL: (f32, f32) = (19.0, 16.0);

const T_DAY: usize = 1;
const T_FLIP: usize = 2;
const FLIP_MS: f32 = 260.0;

const PREVIOUS: u32 = 1;
const NEXT: u32 = 2;
const TITLE: u32 = 3;
/// Back to today's sheet.
const TODAY: u32 = 4;
/// Days start here.
const DAY: u32 = 100;

type Date = (u16, u16, u16);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Day,
    Month,
}

pub struct Calendar {
    side: Side,
    /// The day of the sheet, and the month of its back.
    shown: Date,
    today: Date,
    /// When it began to turn over, and to what.
    flip: Option<(std::time::Instant, Side)>,
}

fn today() -> Date {
    let t = clock::now();
    (t.year(), t.month(), t.day())
}

/// The month `by` months away.
fn moved((y, m, _): Date, by: i32) -> Date {
    let n = i32::from(y) * 12 + i32::from(m) - 1 + by;
    ((n.div_euclid(12)) as u16, (n.rem_euclid(12) + 1) as u16, 1)
}

/// The first of the 42 days a month is shown in: before the first, on the first day of a
/// week, as days from the first.
fn lead((y, m, _): Date, week_starts: u32) -> i32 {
    ((clock::weekday(y, m, 1) + 7 - week_starts) % 7) as i32
}

fn ms_until_tomorrow() -> u32 {
    let t = clock::now();
    let s = u32::from(t.hour()) * 3600 + u32::from(t.minute()) * 60 + u32::from(t.second());
    86_400u32.saturating_sub(s).max(1) * 1000 + 500
}

fn picture((y, m, d): Date, what: &str) -> String {
    String::from_utf16_lossy(&clock::date(y, m, d).date_picture(what))
}

impl Calendar {
    pub fn new(opts: &Opts) -> Self {
        let today = today();
        Self {
            side: if opts.is_on("month", false) {
                Side::Month
            } else {
                Side::Day
            },
            shown: today,
            today,
            flip: None,
        }
    }

    fn turn(&mut self, cx: &mut Cx<'_>, to: Side) {
        if crow_win32::access::animations() {
            self.flip = Some((std::time::Instant::now(), to));
            cx.win.set_timer(T_FLIP, 15);
        } else {
            self.side = to;
        }
        cx.opts.set_on("month", to == Side::Month);
        cx.save = true;
        cx.redraw = true;
    }

    fn look(&mut self, cx: &mut Cx<'_>) {
        cx.win.set_timer(T_DAY, ms_until_tomorrow());
        let now = today();
        if now != self.today {
            if self.shown == self.today {
                self.shown = now;
            }
            self.today = now;
            cx.redraw = true;
        }
    }

    /// The days of the month, each with its place.
    fn days(&self) -> impl Iterator<Item = (u16, Rect)> {
        let (y, m, _) = self.shown;
        let lead = lead(self.shown, clock::first_day_of_week());
        (0..clock::days_in_month(y, m)).map(move |i| {
            let at = lead + i32::from(i);
            let x = (W - 7.0 * CELL.0) / 2.0 + (at % 7) as f32 * CELL.0;
            let y = HEAD + 20.0 + (at / 7) as f32 * CELL.1;
            (i + 1, Rect::new(x, y, CELL.0, CELL.1))
        })
    }

    fn corner(&self) -> Option<Rect> {
        (self.side == Side::Day && self.shown != self.today)
            .then(|| Rect::new(W - 30.0, H - 30.0, 30.0, 30.0))
    }

    fn arrows() -> [Rect; 2] {
        [
            Rect::new(4.0, 4.0, 24.0, HEAD - 8.0),
            Rect::new(W - 28.0, 4.0, 24.0, HEAD - 8.0),
        ]
    }

    fn draw_paper(c: &mut Canvas<'_>) {
        let sheet = Rect::new(0.0, 0.0, W, H);
        c.shadow(sheet, 7.0, 3.0, 12.0, black(0.42));
        // The sheets below.
        let below = [
            (4.0, Color::rgba(206, 208, 214, 1.0)),
            (2.0, Color::rgba(226, 228, 232, 1.0)),
        ];
        for (d, color) in below {
            c.fill_round_rect(Rect::new(d * 0.5, d, W - d, H - d + 1.0), 7.0, color);
        }
        c.fill_round_rect_vgradient(
            Rect::new(0.0, 0.0, W, H - 3.0),
            7.0,
            Color::rgba(255, 255, 255, 1.0),
            Color::rgba(240, 241, 244, 1.0),
        );
        c.clip(Rect::new(0.0, 0.0, W, HEAD), |c| {
            c.fill_round_rect_vgradient(
                Rect::new(0.0, 0.0, W, HEAD + 10.0),
                7.0,
                Color::rgba(238, 78, 66, 1.0),
                Color::rgba(196, 36, 32, 1.0),
            );
            c.fill_rect(Rect::new(0.0, 0.0, W, HEAD * 0.48), white(0.10));
        });
        c.fill_rect(Rect::new(0.0, HEAD, W, 1.0), black(0.22));
        // The holes it hangs by.
        for x in [W * 0.28, W * 0.72] {
            c.fill_ellipse(x, 5.5, 3.0, 3.0, black(0.30));
        }
    }

    fn draw_day(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let name = picture(self.shown, "dddd");
        let t = Type::display(14.0).semibold().center();
        kit.text(c, &name, t, Rect::new(4.0, 7.0, W - 8.0, 24.0), white(1.0));
        let day = self.shown.2.to_string();
        let t = Type::display(74.0).semibold().center();
        let ink = Color::rgba(46, 50, 58, 1.0);
        kit.text(c, &day, t, Rect::new(0.0, HEAD + 1.0, W, 88.0), ink);
        let month = picture(self.shown, "MMMM yyyy");
        let t = Type::text(12.5).center();
        let grey = Color::rgba(98, 104, 116, 1.0);
        kit.text(c, &month, t, Rect::new(4.0, H - 34.0, W - 8.0, 22.0), grey);
        if self.corner().is_some() {
            // The corner lifts: today's sheet is behind it.
            let hot = look.hot == Some(TODAY);
            let k = if hot { 26.0 } else { 20.0 };
            let (r, b) = (W, H - 3.0);
            c.fill_polygon(
                &[(r - k, b), (r, b - k), (r, b)],
                Color::rgba(214, 52, 44, 1.0),
            );
            c.fill_polygon(
                &[(r - k, b), (r, b - k), (r - k + 4.0, b - k + 4.0)],
                Color::rgba(222, 224, 230, 1.0),
            );
        }
    }

    fn draw_month(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let title = picture(self.shown, "MMMM yyyy");
        let t = Type::text(11.5).semibold().center();
        kit.text(
            c,
            &title,
            t,
            Rect::new(26.0, 5.0, W - 52.0, 26.0),
            white(1.0),
        );
        let buttons = [(PREVIOUS, "\u{E76B}"), (NEXT, "\u{E76C}")];
        for ((id, glyph), r) in buttons.into_iter().zip(Self::arrows()) {
            if look.hot == Some(id) {
                c.fill_round_rect(r, 5.0, white(0.22));
            }
            kit.text(c, glyph, Type::glyph(9.0), r, white(1.0));
        }
        let first = clock::first_day_of_week();
        let small = Type::text(9.0).center();
        let grey = Color::rgba(140, 146, 158, 1.0);
        for i in 0..7u32 {
            // 7 January 2024 was a Sunday.
            let name = picture((2024, 1, 7 + ((first + i) % 7) as u16), "ddd");
            let name: String = name.chars().take(2).collect();
            let x = (W - 7.0 * CELL.0) / 2.0 + i as f32 * CELL.0;
            kit.text(
                c,
                &name,
                small,
                Rect::new(x, HEAD + 3.0, CELL.0, 16.0),
                grey,
            );
        }
        let t = Type::text(10.5).center();
        let ink = Color::rgba(46, 50, 58, 1.0);
        let red = Color::rgba(208, 44, 38, 1.0);
        for (d, r) in self.days() {
            let is_today = (self.shown.0, self.shown.1, d) == self.today;
            let mid = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            if is_today {
                c.fill_ellipse(mid.0, mid.1, 8.0, 8.0, red);
            } else if look.hot == Some(DAY + u32::from(d)) {
                c.fill_ellipse(mid.0, mid.1, 8.0, 8.0, black(0.10));
            }
            let color = if is_today { white(1.0) } else { ink };
            kit.text(c, &d.to_string(), t, r, color);
        }
    }
}

impl Gadget for Calendar {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn has_settings(&self) -> bool {
        false
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (side, x) = match self.flip {
            None => (self.side, 1.0),
            Some((at, to)) => {
                let t = (at.elapsed().as_secs_f32() * 1000.0 / FLIP_MS).min(1.0);
                let x = (t * core::f32::consts::PI).cos().abs().max(0.02);
                (if t < 0.5 { self.side } else { to }, x)
            }
        };
        c.scaled((W / 2.0, 0.0), (x, 1.0), |c| {
            Self::draw_paper(c);
            match side {
                Side::Day => self.draw_day(c, kit, look),
                Side::Month => self.draw_month(c, kit, look),
            }
        });
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        match self.side {
            Side::Day => self.corner().filter(|r| r.contains(x, y)).map(|_| TODAY),
            Side::Month => {
                let [a, b] = Self::arrows();
                if a.contains(x, y) {
                    Some(PREVIOUS)
                } else if b.contains(x, y) {
                    Some(NEXT)
                } else if y < HEAD {
                    Some(TITLE)
                } else {
                    self.days()
                        .find(|(_, r)| r.contains(x, y))
                        .map(|(d, _)| DAY + u32::from(d))
                }
            }
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.look(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.look(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, id: usize) {
        if id == T_DAY {
            return self.look(cx);
        }
        if let Some((at, to)) = self.flip
            && at.elapsed().as_secs_f32() * 1000.0 >= FLIP_MS
        {
            self.side = to;
            self.flip = None;
        }
        if self.flip.is_none() {
            cx.win.kill_timer(T_FLIP);
        }
        cx.redraw = true;
    }

    fn grab(&mut self, _cx: &mut Cx<'_>, hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        match hit {
            // A day may be dragged by.
            Some(PREVIOUS | NEXT) => Grab::Click,
            _ => Grab::Move,
        }
    }

    fn click(&mut self, cx: &mut Cx<'_>, hit: Option<u32>) {
        match (self.side, hit) {
            (Side::Day, Some(TODAY)) => {
                self.shown = self.today;
                cx.redraw = true;
            }
            (Side::Day, _) => self.turn(cx, Side::Month),
            (Side::Month, Some(PREVIOUS)) => {
                self.shown = moved(self.shown, -1);
                cx.redraw = true;
            }
            (Side::Month, Some(NEXT)) => {
                self.shown = moved(self.shown, 1);
                cx.redraw = true;
            }
            (Side::Month, Some(day)) if day > DAY => {
                self.shown.2 = (day - DAY) as u16;
                self.turn(cx, Side::Day);
            }
            (Side::Month, _) => {
                self.shown = self.today;
                self.turn(cx, Side::Day);
            }
        }
    }

    fn wheel(&mut self, cx: &mut Cx<'_>, notches: f32) {
        if self.side == Side::Month {
            self.shown = moved(self.shown, if notches > 0.0 { -1 } else { 1 });
            cx.redraw = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_follow_each_other() {
        assert_eq!(moved((2026, 12, 10), 1), (2027, 1, 1));
        assert_eq!(moved((2026, 1, 10), -1), (2025, 12, 1));
        assert_eq!(moved((2026, 6, 10), 0), (2026, 6, 1));
    }

    #[test]
    fn weeks_start_where_they_should() {
        // 1 December 2026 is a Tuesday.
        assert_eq!(lead((2026, 12, 1), 1), 1);
        assert_eq!(lead((2026, 12, 1), 0), 2);
        assert_eq!(lead((2026, 12, 1), 3), 6);
    }
}
