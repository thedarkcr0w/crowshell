//! Words on the desktop: a greeting by the time of day, a line of one's own, a countdown, a
//! heading for a part of the desktop, and a thin line between parts.

use crow_render::{Align, Canvas, Paragraph, Rect};
use crow_theme::FONT_DISPLAY;
use crow_win32::clock;

use crate::gadget::{Cx, Gadget, Kit, Look};
use crate::month;
use crate::options::Control;
use crate::store::Opts;
use crate::style::{
    self, Ink, Shade, Sheet, Tone, align_control, arm_clock, face, look_controls, picture, row,
    stack,
};

const T_TICK: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Design {
    Greeting,
    Quote,
    Countdown,
    Label,
    Line,
}

impl Design {
    fn read(opts: &Opts) -> Self {
        match opts.get("design") {
            Some("quote") => Design::Quote,
            Some("countdown") => Design::Countdown,
            Some("label") => Design::Label,
            Some("line") => Design::Line,
            _ => Design::Greeting,
        }
    }
}

/// What one says at an hour.
fn greeting(hour: u16) -> &'static str {
    match hour {
        5..12 => "Good morning",
        12..18 => "Good afternoon",
        18..23 => "Good evening",
        _ => "Good night",
    }
}

pub struct Words {
    design: Design,
    opts: Opts,
    ink: Ink,
    sheet: Sheet,
    /// What the sheet says, to see whether it still does.
    said: String,
    sample: bool,
}

impl Words {
    pub fn new(kit: &Kit, opts: &Opts) -> Self {
        let mut w = Self {
            design: Design::Greeting,
            opts: opts.clone(),
            ink: Ink::read(opts, ("white", "accent", Shade::Soft)),
            sheet: Sheet::default(),
            said: String::new(),
            sample: false,
        };
        w.read(kit, opts);
        w
    }

    fn read(&mut self, kit: &Kit, opts: &Opts) {
        self.design = Design::read(opts);
        self.ink = Ink::read(opts, ("white", "accent", Shade::Soft));
        self.opts = opts.clone();
        self.compose(kit);
    }

    /// What it says depends on this.
    fn now(&self) -> String {
        let t = clock::now();
        let hour = if self.sample { 19 } else { t.hour() };
        format!("{}|{}", greeting(hour), picture(&t, "yyyyMMdd"))
    }

    fn compose(&mut self, kit: &Kit) {
        self.said = self.now();
        let sheet = match self.design {
            Design::Greeting => self.greeting(kit),
            Design::Quote => self.quote(kit),
            Design::Countdown => self.countdown(kit),
            Design::Label => self.label(kit),
            Design::Line => self.line(),
        };
        self.sheet = sheet.fitted(&self.ink);
    }

    fn greeting(&self, kit: &Kit) -> Sheet {
        let o = &self.opts;
        let t = clock::now();
        let says = greeting(if self.sample { 19 } else { t.hour() });
        let name = o.get("name").unwrap_or("").trim();
        let says = match name {
            "" => format!("{says}."),
            n => format!("{says}, {n}."),
        };
        let date = picture(&t, "dddd, d MMMM");
        let align = match o.get("align") {
            None => Align::Leading,
            Some("center") => Align::Center,
            _ => Align::Trailing,
        };
        stack(
            kit,
            &[
                row(
                    says,
                    face(o, FONT_DISPLAY, 58.0, 350).spaced(-1.0),
                    Tone::Main(1.0),
                    0.0,
                ),
                row(
                    date,
                    face(o, FONT_DISPLAY, 19.0, 400).spaced(0.4),
                    Tone::Main(0.88),
                    30.0,
                ),
            ],
            align,
        )
    }

    fn width(&self, usual: f32) -> f32 {
        self.opts.number("w").unwrap_or(usual).clamp(60.0, 4000.0)
    }

    fn quote(&self, kit: &Kit) -> Sheet {
        let o = &self.opts;
        let text = o.get("text").unwrap_or("Make something small today.");
        let w = self.width(440.0);
        let f = face(o, "Georgia", 36.0, 400).slanted(o.is_on("slant", true));
        let align = match o.get("align") {
            None => Align::Leading,
            Some("center") => Align::Center,
            _ => Align::Trailing,
        };
        let mut s = Sheet::new(w, 0.0);
        let p = Paragraph {
            width: w,
            align,
            leading: 1.32,
        };
        let mut h = s.paragraph(kit, text, &f, (0.0, 0.0), p, Tone::Main(1.0));
        if let Some(by) = o.get("name").filter(|b| !b.trim().is_empty()) {
            let small = face(o, FONT_DISPLAY, 14.0, 400).spaced(1.6);
            let x = match align {
                Align::Leading => 0.0,
                Align::Center => w / 2.0,
                Align::Trailing => w,
            };
            let y = h + 26.0;
            s.text(kit, by, &small, (x, y), align, Tone::Mark(1.0));
            h = y + 6.0;
        }
        s.h = h.ceil();
        s
    }

    fn countdown(&self, kit: &Kit) -> Sheet {
        let o = &self.opts;
        let t = clock::now();
        let today = (t.year(), t.month(), t.day());
        let usual = format!("{}-01-01", t.year() + 1);
        let date = o.get("date").unwrap_or(&usual);
        let found = day_of(date, today);
        let name = match (o.get("text"), o.get("date")) {
            (Some(s), _) => s.to_string(),
            (None, None) => (t.year() + 1).to_string(),
            (None, Some(_)) => "then".into(),
        };
        let Some((d, _)) = found else {
            let f = face(o, FONT_DISPLAY, 18.0, 400);
            let says = "Write a date like 2027-05-01 in the options.";
            return stack(kit, &[row(says, f, Tone::Main(1.0), 0.0)], Align::Leading);
        };
        let number = |d: (u16, u16, u16)| clock::day_number(d.0, d.1, d.2);
        let days = number(d) - number(today);
        let says = match days {
            0 => format!("today: {name}"),
            1 => format!("day until {name}"),
            -1 => format!("day since {name}"),
            n if n > 0 => format!("days until {name}"),
            _ => format!("days since {name}"),
        };
        stack(
            kit,
            &[
                row(
                    days.abs().to_string(),
                    face(o, FONT_DISPLAY, 130.0, 700).spaced(-4.0),
                    Tone::Main(1.0),
                    0.0,
                ),
                row(
                    says,
                    face(o, FONT_DISPLAY, 20.0, 400).spaced(0.4),
                    Tone::Main(0.92),
                    26.0,
                ),
            ],
            style::align(o),
        )
    }

    fn label(&self, kit: &Kit) -> Sheet {
        let o = &self.opts;
        let text = o.get("text").unwrap_or("Projects").to_uppercase();
        let f = face(o, FONT_DISPLAY, 20.0, 600).spaced(7.0);
        let mut s = stack(kit, &[row(text, f, Tone::Main(1.0), 0.0)], Align::Leading);
        if o.is_on("line", true) {
            let w = self.width(s.w.max(220.0)).max(s.w);
            let y = s.h + 8.0;
            s.bar(Rect::new(0.0, y, w, 2.0), 1.0, Tone::Mark(1.0));
            (s.w, s.h) = (w, y + 4.0);
        }
        s
    }

    fn line(&self) -> Sheet {
        let thick = self.opts.number("thick").unwrap_or(2.0).clamp(0.5, 40.0);
        let long = self.width(420.0);
        let tall = self.opts.get("way") == Some("down");
        // Room to take hold of it.
        let wide = thick.max(12.0);
        let off = (wide - thick) / 2.0;
        let (w, h) = if tall { (wide, long) } else { (long, wide) };
        let mut s = Sheet::new(w, h);
        let r = match tall {
            true => Rect::new(off, 0.0, thick, long),
            false => Rect::new(0.0, off, long, thick),
        };
        s.bar(r, thick / 2.0, Tone::Main(0.9));
        s
    }
}

impl Gadget for Words {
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
        self.wake(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.wake(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        cx.win.kill_timer(T_TICK);
        if !matches!(self.design, Design::Greeting | Design::Countdown) {
            return;
        }
        arm_clock(cx, T_TICK, false);
        if self.now() != self.said {
            self.compose(cx.kit);
            cx.redraw = true;
        }
    }

    fn free_size(&self) -> Option<((f32, f32), (f32, f32))> {
        match self.design {
            Design::Quote | Design::Line => Some(((60.0, 10.0), (4000.0, 4000.0))),
            _ => None,
        }
    }

    fn resize(&mut self, cx: &mut Cx<'_>, w: f32, h: f32) {
        let tall = self.design == Design::Line && self.opts.get("way") == Some("down");
        let pad = if self.ink.back == style::Back::None {
            0.0
        } else {
            2.0 * style::PAD
        };
        let w = (if tall { h } else { w } - pad).max(60.0).round();
        cx.opts.set("w", w.to_string());
        let opts = cx.opts.clone();
        self.read(cx.kit, &opts);
        cx.redraw = true;
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        let text = |key, label, hint| Control::Text { key, label, hint };
        let aligned = Control::choice(
            "align",
            "Text",
            &[("", "Left"), ("center", "Center"), ("right", "Right")],
        );
        let mut v = match self.design {
            Design::Greeting => vec![text("name", "Your name", "Nobody"), aligned],
            Design::Quote => vec![
                text("text", "Words", "Make something small today."),
                text("name", "Below them", "Nothing"),
                Control::switch("slant", "Slanted", true),
                aligned,
            ],
            Design::Countdown => vec![
                text("date", "Date", "2027-05-01, or 12-24 for every year"),
                text("text", "What is then", "Christmas"),
                align_control(),
            ],
            Design::Label => vec![
                text("text", "Words", "Projects"),
                Control::switch("line", "Line below", true),
            ],
            Design::Line => vec![
                Control::choice("way", "Goes", &[("", "Across"), ("down", "Down")]),
                Control::Slider {
                    key: "thick",
                    label: "Thickness",
                    range: (0.5, 12.0, 0.5),
                    usual: 2.0,
                    unit: "",
                },
            ],
        };
        v.extend(look_controls(
            ("white", "accent"),
            self.design != Design::Line,
        ));
        v
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        let opts = cx.opts.clone();
        self.read(cx.kit, &opts);
        self.wake(cx);
        cx.redraw = true;
    }

    fn show_sample(&mut self, kit: &Kit) {
        self.sample = true;
        self.compose(kit);
    }
}

/// The day that is counted to: the next one, and of a day that is over, since when.
fn day_of(date: &str, today: (u16, u16, u16)) -> Option<((u16, u16, u16), String)> {
    let first = |from| month::coming(date, from).into_iter().next();
    first(today).or_else(|| first((1900, 1, 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_to_the_next_one() {
        let day = |s| day_of(s, (2026, 12, 10)).map(|d| d.0);
        assert_eq!(day("12-24"), Some((2026, 12, 24)));
        assert_eq!(day("12-01"), Some((2027, 12, 1)));
        assert_eq!(day("2027-05-01"), Some((2027, 5, 1)));
        // One that is over counts up.
        assert_eq!(day("2020-05-01"), Some((2020, 5, 1)));
        assert_eq!(day("soon"), None);
    }

    #[test]
    fn says_what_fits_the_hour() {
        assert_eq!(greeting(4), "Good night");
        assert_eq!(greeting(5), "Good morning");
        assert_eq!(greeting(12), "Good afternoon");
        assert_eq!(greeting(22), "Good evening");
        assert_eq!(greeting(23), "Good night");
    }

    #[test]
    fn every_design_is_laid_out() {
        let kit = Kit::new().unwrap();
        for d in crate::designs::of_kind(crate::gadget::Kind::Words) {
            let (w, h) = d.sample(&kit).size();
            assert!(w > 100.0 && h > 8.0, "{}", d.name);
        }
        // A date that cannot be one says how to write it.
        let mut o = Opts::default();
        o.set("design", "countdown");
        o.set("date", "soon");
        assert!(Words::new(&kit, &o).size().0 > 200.0);
    }
}
