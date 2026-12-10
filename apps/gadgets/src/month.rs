//! Calendars of type: the month as a grid or as dots, the week, the day's number, the time
//! beside the month, and the user's own dates.

use crow_render::{Align, Canvas, Rect};
use crow_theme::FONT_DISPLAY;
use crow_win32::clock::{self, LocalTime};

use crate::gadget::{Cx, Gadget, Kit, Look};
use crate::options::Control;
use crate::store::Opts;
use crate::style::{
    self, Ink, Shade, Sheet, Tone, align_control, arm_clock, cap, face, look_controls, picture,
    pieces, row, stack,
};

const T_TICK: usize = 1;

type Date = (u16, u16, u16);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Design {
    Grid,
    Week,
    Date,
    Dots,
    Agenda,
    Panel,
}

impl Design {
    fn read(opts: &Opts) -> Self {
        match opts.get("design") {
            Some("week") => Design::Week,
            Some("date") => Design::Date,
            Some("dots") => Design::Dots,
            Some("agenda") => Design::Agenda,
            Some("panel") => Design::Panel,
            _ => Design::Grid,
        }
    }
}

fn day_of(t: &LocalTime) -> Date {
    (t.year(), t.month(), t.day())
}

fn number((y, m, d): Date) -> i64 {
    clock::day_number(y, m, d)
}

fn says((y, m, d): Date, what: &str) -> String {
    picture(&clock::date(y, m, d), what)
}

/// The first day of the week: what the user picked, or Windows'.
fn week_starts(opts: &Opts) -> u32 {
    match opts.get("first") {
        Some("monday") => 1,
        Some("sunday") => 0,
        _ => clock::first_day_of_week(),
    }
}

/// The days' short names, one to three letters of them.
fn day_names(first: u32, letters: usize) -> Vec<String> {
    (0..7)
        .map(|i| {
            // 7 January 2024 was a Sunday.
            let name = says((2024, 1, 7 + ((first + i) % 7) as u16), "ddd");
            name.chars().take(letters).collect()
        })
        .collect()
}

/// A date and what is on it: "2026-12-24 Christmas Eve", "12-24 Christmas Eve" (every year).
fn parse_date(s: &str, today: Date) -> Option<(Date, String)> {
    let (date, text) = s.trim().split_once(' ').unwrap_or((s.trim(), ""));
    let n: Vec<u16> = date
        .split('-')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let ok = |(y, m, d): Date| {
        ((1..=12).contains(&m) && d >= 1 && d <= clock::days_in_month(y, m)).then_some((y, m, d))
    };
    let when = match n[..] {
        [y, m, d] if (1900..3000).contains(&y) => ok((y, m, d))?,
        // The next time there is such a day: 29 February is not in every year.
        [m, d] => (0..9)
            .filter_map(|n| ok((today.0 + n, m, d)))
            .find(|d| number(*d) >= number(today))?,
        _ => return None,
    };
    Some((when, text.trim().to_string()))
}

/// The user's dates that are still to come, the nearest first.
pub fn coming(list: &str, today: Date) -> Vec<(Date, String)> {
    let mut v: Vec<(Date, String)> = list
        .split([';', '\n'])
        .filter_map(|s| parse_date(s, today))
        .filter(|(d, _)| number(*d) >= number(today))
        .collect();
    v.sort_by_key(|(d, _)| number(*d));
    v
}

/// "today", "tomorrow", "in 12 days".
fn away(days: i64) -> String {
    match days {
        0 => "today".into(),
        1 => "tomorrow".into(),
        n => format!("in {n} days"),
    }
}

pub struct Month {
    design: Design,
    opts: Opts,
    ink: Ink,
    sheet: Sheet,
    /// Months away from this one, by the wheel.
    shift: i32,
    sample: bool,
}

impl Month {
    pub fn new(kit: &Kit, opts: &Opts) -> Self {
        let mut m = Self {
            design: Design::Grid,
            opts: opts.clone(),
            ink: Ink::read(opts, ("white", "accent", Shade::Soft)),
            sheet: Sheet::default(),
            shift: 0,
            sample: false,
        };
        m.read(kit, opts);
        m
    }

    fn read(&mut self, kit: &Kit, opts: &Opts) {
        self.design = Design::read(opts);
        self.ink = Ink::read(opts, ("white", "accent", Shade::Soft));
        self.opts = opts.clone();
        self.compose(kit);
    }

    fn compose(&mut self, kit: &Kit) {
        let t = clock::now();
        let sheet = match self.design {
            Design::Grid => self.grid(kit, &t, true),
            Design::Week => self.week(kit, &t),
            Design::Date => self.date(kit, &t),
            Design::Dots => self.dots(kit, &t),
            Design::Agenda => self.agenda(kit, &t),
            Design::Panel => self.panel(kit, &t),
        };
        self.sheet = sheet.fitted(&self.ink);
    }

    /// The month that is shown: its year and number.
    fn shown(&self, t: &LocalTime) -> (u16, u16) {
        let n = i32::from(t.year()) * 12 + i32::from(t.month()) - 1 + self.shift;
        (n.div_euclid(12) as u16, n.rem_euclid(12) as u16 + 1)
    }

    /// The color of a Saturday and a Sunday.
    fn weekend(&self, date: Date) -> bool {
        self.opts.is_on("weekend", true) && matches!(clock::weekday(date.0, date.1, date.2), 0 | 6)
    }

    fn grid(&self, kit: &Kit, t: &LocalTime, title: bool) -> Sheet {
        const CELL: (f32, f32) = (40.0, 36.0);
        let o = &self.opts;
        let first = week_starts(o);
        let (y, m) = self.shown(t);
        let weeks = o.is_on("weeks", false);
        let x0 = if weeks { 38.0 } else { 0.0 };
        let mut s = Sheet::new(x0 + 7.0 * CELL.0, 0.0);
        let mut top = 0.0;
        if title {
            let f = face(o, FONT_DISPLAY, 18.0, 600).spaced(5.0);
            let name = says((y, m, 1), "MMMM").to_uppercase();
            let w = s.text(
                kit,
                &name,
                &f,
                (x0 + 12.0, 16.0),
                Align::Leading,
                Tone::Main(1.0),
            );
            let f = face(o, FONT_DISPLAY, 18.0, 300).spaced(2.0);
            let at = (x0 + 12.0 + w + 16.0, 16.0);
            s.text(kit, &y.to_string(), &f, at, Align::Leading, Tone::Main(0.8));
            top = 34.0;
        }
        let small = face(o, FONT_DISPLAY, 12.0, 600).spaced(0.6);
        for (i, n) in day_names(first, 2).iter().enumerate() {
            let x = x0 + (i as f32 + 0.5) * CELL.0;
            s.text(
                kit,
                n,
                &small,
                (x, top + 18.0),
                Align::Center,
                Tone::Main(0.62),
            );
        }
        top += 30.0;
        let f = face(o, FONT_DISPLAY, 15.0, 400);
        let bold = face(o, FONT_DISPLAY, 15.0, 700);
        let lead = (clock::weekday(y, m, 1) + 7 - first) % 7;
        let up = cap(kit, &f) / 2.0;
        let days = u32::from(clock::days_in_month(y, m));
        for d in 1..=days {
            let at = lead + d - 1;
            let mid = (
                x0 + (at % 7) as f32 * CELL.0 + CELL.0 / 2.0,
                top + (at / 7) as f32 * CELL.1 + CELL.1 / 2.0,
            );
            let date = (y, m, d as u16);
            let today = date == day_of(t);
            if today {
                s.dot(mid, 16.0, Tone::Mark(1.0));
            }
            let tone = match (today, self.weekend(date)) {
                (true, _) => Tone::Is(crate::gadget::white(1.0)),
                (_, true) => Tone::Main(0.62),
                _ => Tone::Main(1.0),
            };
            let f = if today { &bold } else { &f };
            let pos = (mid.0, mid.1 + up);
            s.text(kit, &d.to_string(), f, pos, Align::Center, tone);
        }
        let rows = (lead + days).div_ceil(7);
        if weeks {
            let rule = clock::first_week();
            let f = face(o, FONT_DISPLAY, 11.0, 400);
            for r in 0..rows {
                let d = (r * 7 + 1).saturating_sub(lead).max(1) as u16;
                let n = clock::week_number((y, m, d), first, rule);
                let y = top + (r as f32 + 0.5) * CELL.1 + 4.0;
                s.text(
                    kit,
                    &n.to_string(),
                    &f,
                    (16.0, y),
                    Align::Center,
                    Tone::Main(0.5),
                );
            }
            let line = Rect::new(x0 - 6.0, top + 4.0, 1.0, rows as f32 * CELL.1 - 8.0);
            s.bar(line, 0.5, Tone::Main(0.25));
        }
        // As high for every month, so that nothing below it moves.
        s.h = top + 6.0 * CELL.1 - if rows < 6 { CELL.1 } else { 0.0 };
        s
    }

    fn week(&self, kit: &Kit, t: &LocalTime) -> Sheet {
        const STEP: f32 = 66.0;
        let o = &self.opts;
        let first = week_starts(o);
        let today = number(day_of(t));
        let back = (clock::weekday(t.year(), t.month(), t.day()) + 7 - first) % 7;
        let mut s = Sheet::new(7.0 * STEP, 84.0);
        let small = face(o, FONT_DISPLAY, 12.0, 600).spaced(1.6);
        let big = face(o, FONT_DISPLAY, 25.0, 300);
        let bold = face(o, FONT_DISPLAY, 25.0, 700);
        for (i, name) in day_names(first, 3).iter().enumerate() {
            let n = today - i64::from(back) + i as i64;
            let d = clock::date_of(n);
            let x = (i as f32 + 0.5) * STEP;
            let now = n == today;
            if now {
                let r = Rect::new(x - 27.0, 2.0, 54.0, 80.0);
                s.bar(r, 16.0, Tone::Mark(1.0));
            }
            let is_white = Tone::Is(crate::gadget::white(1.0));
            let (a, b) = match (now, n < today || self.weekend(d)) {
                (true, _) => (is_white, is_white),
                (_, true) => (Tone::Main(0.68), Tone::Main(0.72)),
                _ => (Tone::Main(0.85), Tone::Main(1.0)),
            };
            let name = name.to_uppercase();
            s.text(kit, &name, &small, (x, 28.0), Align::Center, a);
            let f = if now { &bold } else { &big };
            s.text(kit, &d.2.to_string(), f, (x, 64.0), Align::Center, b);
        }
        s
    }

    fn date(&self, kit: &Kit, t: &LocalTime) -> Sheet {
        let o = &self.opts;
        if o.get("look") == Some("below") {
            return stack(
                kit,
                &[
                    row(
                        picture(t, "dddd").to_uppercase(),
                        face(o, FONT_DISPLAY, 18.0, 400).spaced(8.0),
                        Tone::Main(0.95),
                        0.0,
                    ),
                    row(
                        t.day().to_string(),
                        face(o, FONT_DISPLAY, 170.0, 700).spaced(-6.0),
                        Tone::Main(1.0),
                        24.0,
                    )
                    .room("00"),
                    row(
                        picture(t, "MMMM yyyy"),
                        face(o, FONT_DISPLAY, 18.0, 400).spaced(1.0),
                        Tone::Main(0.9),
                        26.0,
                    ),
                ],
                style::align(o),
            );
        }
        let big = face(o, FONT_DISPLAY, 150.0, 700).spaced(-5.0);
        let high = cap(kit, &big);
        let mut s = Sheet::new(0.0, high.ceil());
        let n = format!("{:02}", t.day());
        let w = kit.line("00", &big).map_or(0.0, |l| l.width);
        s.text(kit, &n, &big, (0.0, high), Align::Leading, Tone::Main(1.0));
        let x = w + 24.0;
        s.bar(Rect::new(x, 2.0, 3.0, high - 4.0), 1.5, Tone::Mark(1.0));
        let x = x + 22.0;
        let day = face(o, FONT_DISPLAY, 38.0, 600);
        let month = face(o, FONT_DISPLAY, 24.0, 300);
        let mut widest = 0.0f32;
        for (text, f, y, a) in [
            (picture(t, "dddd"), &day, 0.36, 1.0),
            (picture(t, "MMMM"), &month, 0.68, 0.95),
            (t.year().to_string(), &month, 0.98, 0.7),
        ] {
            let w = s.text(kit, &text, f, (x, high * y), Align::Leading, Tone::Main(a));
            widest = widest.max(w);
        }
        s.w = (x + widest.max(150.0)).ceil();
        s
    }

    fn dots(&self, kit: &Kit, t: &LocalTime) -> Sheet {
        const STEP: f32 = 24.0;
        let o = &self.opts;
        let (y, m) = self.shown(t);
        let first = week_starts(o);
        let today = number(day_of(t));
        let f = face(o, FONT_DISPLAY, 15.0, 600).spaced(4.0);
        let mut s = Sheet::new(7.0 * STEP, 0.0);
        let name = says((y, m, 1), "MMMM").to_uppercase();
        s.text(kit, &name, &f, (4.0, 13.0), Align::Leading, Tone::Main(1.0));
        let days = u32::from(clock::days_in_month(y, m));
        let lead = (clock::weekday(y, m, 1) + 7 - first) % 7;
        for d in 1..=days {
            let at = lead + d - 1;
            let mid = (
                (at % 7) as f32 * STEP + STEP / 2.0,
                34.0 + (at / 7) as f32 * STEP + STEP / 2.0,
            );
            let n = number((y, m, d as u16));
            match n.cmp(&today) {
                core::cmp::Ordering::Less => s.dot(mid, 6.0, Tone::Main(0.95)),
                core::cmp::Ordering::Equal => {
                    s.dot(mid, 7.5, Tone::Mark(1.0));
                }
                core::cmp::Ordering::Greater => s.hoop(mid, 5.2, 1.5, Tone::Main(0.5)),
            }
        }
        s.h = 34.0 + (lead + days).div_ceil(7) as f32 * STEP;
        s
    }

    fn agenda(&self, kit: &Kit, t: &LocalTime) -> Sheet {
        let o = &self.opts;
        let today = day_of(t);
        let list = o.get("items").unwrap_or("");
        let own = coming(list, today);
        let sample = self.sample && own.is_empty();
        let mut all = own;
        if sample {
            let n = number(today);
            for (d, s) in [
                (0, "Band practice"),
                (3, "Lena\u{2019}s birthday"),
                (14, "To the sea"),
            ] {
                all.push((clock::date_of(n + d), s.to_string()));
            }
        }
        const W: f32 = 320.0;
        const ROW: f32 = 54.0;
        let most = o.number("most").map_or(5, |n| n as usize).clamp(1, 12);
        all.truncate(most);
        let head = face(o, FONT_DISPLAY, 15.0, 600).spaced(4.0);
        let big = face(o, FONT_DISPLAY, 27.0, 300);
        let small = face(o, FONT_DISPLAY, 11.0, 600).spaced(1.2);
        let text = face(o, FONT_DISPLAY, 16.0, 600);
        let note = face(o, FONT_DISPLAY, 13.0, 400);
        let mut s = Sheet::new(W, 34.0 + all.len().max(1) as f32 * ROW);
        let title = o.get("title").unwrap_or("Dates").to_uppercase();
        s.text(
            kit,
            &title,
            &head,
            (0.0, 13.0),
            Align::Leading,
            Tone::Main(1.0),
        );
        if all.is_empty() {
            let f = face(o, FONT_DISPLAY, 14.0, 400);
            let lead = Align::Leading;
            s.text(kit, "No dates yet.", &f, (0.0, 52.0), lead, Tone::Main(0.9));
            let says = "Write some in the options.";
            s.text(kit, says, &f, (0.0, 73.0), lead, Tone::Main(0.7));
            return s;
        }
        for (i, (d, what)) in all.iter().enumerate() {
            let y = 34.0 + i as f32 * ROW;
            let days = number(*d) - number(today);
            let day = d.2.to_string();
            let month = says(*d, "MMM").to_uppercase();
            let mark = days == 0;
            let tone = |a| if mark { Tone::Mark(a) } else { Tone::Main(a) };
            s.text(kit, &day, &big, (22.0, y + 24.0), Align::Center, tone(1.0));
            s.text(
                kit,
                &month,
                &small,
                (22.0, y + 40.0),
                Align::Center,
                Tone::Main(0.7),
            );
            s.bar(Rect::new(52.0, y + 4.0, 2.0, 36.0), 1.0, tone(0.5));
            if let Some(l) = style::fitted(kit, what, &text, W - 68.0) {
                s.line(l, (68.0, y + 20.0), Align::Leading, Tone::Main(1.0));
            }
            let when = format!("{}, {}", says(*d, "dddd"), away(days));
            s.text(
                kit,
                &when,
                &note,
                (68.0, y + 39.0),
                Align::Leading,
                Tone::Main(0.75),
            );
        }
        s
    }

    fn panel(&self, kit: &Kit, t: &LocalTime) -> Sheet {
        let o = &self.opts;
        let grid = self.grid(kit, t, false);
        let hms = match self.sample {
            true => (10, 24, 0),
            false => (t.hour(), t.minute(), 0),
        };
        let p = pieces(o, hms);
        let left = 210.0;
        let mut s = Sheet::new(left + 36.0 + grid.w, grid.h.max(236.0));
        let gx = left + 36.0;
        let mid = s.h / 2.0;
        let day = face(o, FONT_DISPLAY, 17.0, 600).spaced(4.0);
        let time = face(o, FONT_DISPLAY, 76.0, 300).spaced(-2.0);
        let date = face(o, FONT_DISPLAY, 17.0, 400);
        let y = mid + cap(kit, &time) / 2.0;
        let x = left / 2.0;
        let name = picture(t, "dddd").to_uppercase();
        let up = y - cap(kit, &time) - 24.0;
        s.text(kit, &name, &day, (x, up), Align::Center, Tone::Main(0.92));
        let now = format!("{}:{}", p.hour, p.minute);
        s.text(kit, &now, &time, (x, y), Align::Center, Tone::Main(1.0));
        let mut says = picture(t, "d MMMM yyyy");
        if !p.half.is_empty() {
            says = format!("{}  \u{00B7}  {says}", p.half);
        }
        s.text(
            kit,
            &says,
            &date,
            (x, y + 36.0),
            Align::Center,
            Tone::Main(0.85),
        );
        let line = Rect::new(left + 10.0, 14.0, 1.0, s.h - 28.0);
        s.bar(line, 0.5, Tone::Main(0.22));
        let top = (s.h - grid.h) / 2.0;
        s.join(grid, (gx, top));
        s
    }
}

impl Gadget for Month {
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
        arm_clock(cx, T_TICK, false);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        cx.win.kill_timer(T_TICK);
        arm_clock(cx, T_TICK, false);
        let t = clock::now();
        // Only the panel shows the time; the others change at midnight.
        if self.design == Design::Panel || (t.hour(), t.minute()) == (0, 0) {
            self.compose(cx.kit);
            cx.redraw = true;
        }
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        arm_clock(cx, T_TICK, false);
        self.compose(cx.kit);
        cx.redraw = true;
    }

    fn wheel(&mut self, cx: &mut Cx<'_>, notches: f32) {
        if matches!(self.design, Design::Grid | Design::Dots) {
            self.shift += if notches > 0.0 { -1 } else { 1 };
            self.compose(cx.kit);
            cx.redraw = true;
        }
    }

    fn double_click(&mut self, cx: &mut Cx<'_>, _hit: Option<u32>) {
        // Back to this month.
        if std::mem::take(&mut self.shift) != 0 {
            self.compose(cx.kit);
            cx.redraw = true;
        }
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        let mut v = Vec::new();
        let d = self.design;
        if d != Design::Agenda && d != Design::Date {
            v.push(Control::choice(
                "first",
                "Weeks begin on",
                &[
                    ("", "As Windows"),
                    ("monday", "Monday"),
                    ("sunday", "Sunday"),
                ],
            ));
        }
        match d {
            Design::Grid | Design::Panel => v.extend([
                Control::switch("weeks", "Week numbers", false),
                Control::switch("weekend", "Weekends fainter", true),
            ]),
            Design::Date => {
                v.push(Control::choice(
                    "look",
                    "Words",
                    &[("", "Beside"), ("below", "Above and below")],
                ));
                if self.opts.get("look") == Some("below") {
                    v.push(align_control());
                }
            }
            Design::Agenda => v.extend([
                Control::Text {
                    key: "title",
                    label: "Heading",
                    hint: "Dates",
                },
                Control::Text {
                    key: "items",
                    label: "Dates (2027-05-01 Trip; 12-24 every year)",
                    hint: "2027-05-01 Trip; 12-24 Christmas Eve",
                },
                Control::Slider {
                    key: "most",
                    label: "At most",
                    range: (1.0, 12.0, 1.0),
                    usual: 5.0,
                    unit: "",
                },
            ]),
            _ => {}
        }
        if d == Design::Panel {
            v.push(style::hours_control());
        }
        v.extend(look_controls(("white", "accent"), true));
        v
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        let opts = cx.opts.clone();
        self.shift = 0;
        self.read(cx.kit, &opts);
        cx.redraw = true;
    }

    fn show_sample(&mut self, kit: &Kit) {
        self.sample = true;
        self.compose(kit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_come_in_order() {
        let today = (2026, 12, 10);
        let list =
            "2027-05-01 Trip; 12-24 Christmas Eve ;12-01 Past;2020-01-01 Long ago; 99-99 no;";
        let v = coming(list, today);
        let names: Vec<&str> = v.iter().map(|d| d.1.as_str()).collect();
        // 1 December comes again next year.
        assert_eq!(names, ["Christmas Eve", "Trip", "Past"]);
        assert_eq!(v[2].0, (2027, 12, 1));
        assert_eq!(coming("2026-12-10", today).len(), 1);
        // A day that isn't in every year.
        assert_eq!(coming("02-29 Leap", today)[0].0, (2028, 2, 29));
        assert_eq!(coming("02-29", (2028, 2, 29))[0].0, (2028, 2, 29));
        assert!(coming("02-30", today).is_empty());
    }

    #[test]
    fn every_design_is_laid_out() {
        let kit = Kit::new().unwrap();
        for d in crate::designs::of_kind(crate::gadget::Kind::Month) {
            let (w, h) = d.sample(&kit).size();
            assert!(w > 100.0 && h > 60.0, "{}", d.name);
        }
    }
}
