//! How the gadgets made of type look: their colors, fonts and shadows, which the user picks,
//! and the [`Sheet`] they are composed on. A sheet is made when what it says changes, and is
//! then drawn as often as needed.

use std::rc::Rc;

use crow_render::{Align, Canvas, Color, Face, Line, Paint, Paragraph, Pen, Rect};
use crow_win32::clock::{self, LocalTime};

use crate::gadget::{Cx, Kit, Seen, black, white};
use crate::options::Control;
use crate::store::Opts;

/// Text that reads on any wallpaper needs one of these.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shade {
    None,
    Soft,
    Line,
    Glow,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Back {
    None,
    Dark,
    Light,
    Glass,
}

/// What a sheet is drawn with.
#[derive(Clone, Copy, Debug)]
pub struct Ink {
    pub color: Color,
    /// What the color goes over into, from top to bottom.
    pub fade: Option<Color>,
    /// The second color, for what stands out.
    pub mark: Color,
    pub shade: Shade,
    pub back: Back,
    /// The user picked no color, and the wallpaper there is light.
    pub dark: bool,
    /// It has the design's color, and nothing behind it.
    pub plain: bool,
}

/// A soft shadow under a rounded rectangle.
pub fn shadow(c: &mut Canvas<'_>, r: Rect, radius: f32, blur: f32, a: f32) {
    c.soft(blur, (0.0, blur * 0.2), black(a), |c| {
        c.fill_round_rect(r, radius, white(1.0))
    });
}

/// A color as it is kept: a name or "#rrggbb".
pub fn parse_color(s: &str) -> Option<Color> {
    match s {
        "white" => return Some(white(1.0)),
        "black" => return Some(Color::rgba(22, 22, 26, 1.0)),
        "accent" => return Some(Color::accent(1.0)),
        _ => {}
    }
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(Color::rgba((n >> 16) as u8, (n >> 8) as u8, n as u8, 1.0))
}

/// A color of a gadget's settings.
pub fn color(opts: &Opts, key: &str, default: &str) -> Color {
    opts.get(key)
        .and_then(parse_color)
        .or_else(|| parse_color(default))
        .unwrap_or(white(1.0))
}

impl Ink {
    /// `usual` is what a design has when the user picked nothing: color, second color, shade.
    pub fn read(opts: &Opts, usual: (&str, &str, Shade)) -> Self {
        let back = match opts.get("back") {
            Some("dark") => Back::Dark,
            Some("light") => Back::Light,
            Some("glass") => Back::Glass,
            _ => Back::None,
        };
        let shade = match opts.get("shade") {
            Some("none") => Shade::None,
            Some("soft") => Shade::Soft,
            Some("line") => Shade::Line,
            Some("glow") => Shade::Glow,
            _ if back != Back::None => Shade::None,
            _ => usual.2,
        };
        let main = match back {
            Back::Light if usual.0 == "white" => "black",
            _ => usual.0,
        };
        Self {
            color: color(opts, "color", main),
            fade: opts.get("fade").and_then(parse_color),
            mark: color(opts, "mark", usual.1),
            shade,
            back,
            dark: false,
            plain: back == Back::None && usual.0 == "white" && opts.get("color").is_none(),
        }
    }

    /// The color.
    pub fn main(&self) -> Color {
        match self.dark && self.plain {
            true => Color::rgba(26, 28, 34, 1.0),
            false => self.color,
        }
    }
}

/// The settings every gadget of type has.
pub fn look_controls(usual: (&'static str, &'static str), fonts: bool) -> Vec<Control> {
    let mut v = vec![Control::Head("Look")];
    if fonts {
        v.push(Control::Font {
            key: "font",
            label: "Font",
        });
        v.push(Control::choice(
            "weight",
            "Weight",
            &[
                ("", "As designed"),
                ("light", "Light"),
                ("regular", "Regular"),
                ("bold", "Bold"),
            ],
        ));
    }
    v.extend([
        Control::Color {
            key: "color",
            label: "Color",
            default: usual.0,
            none: None,
        },
        Control::Color {
            key: "fade",
            label: "Fades into",
            default: "",
            none: Some("Nothing"),
        },
        Control::Color {
            key: "mark",
            label: "Second color",
            default: usual.1,
            none: None,
        },
        Control::choice(
            "shade",
            "Around it",
            &[
                ("", "Usual"),
                ("none", "Nothing"),
                ("soft", "Shadow"),
                ("line", "Outline"),
                ("glow", "Glow"),
            ],
        ),
        Control::choice(
            "back",
            "Behind it",
            &[
                ("", "Nothing"),
                ("glass", "Glass"),
                ("dark", "Dark"),
                ("light", "Light"),
            ],
        ),
    ]);
    v
}

pub fn align_control() -> Control {
    Control::choice(
        "align",
        "Text",
        &[("left", "Left"), ("", "Center"), ("right", "Right")],
    )
}

pub fn hours_control() -> Control {
    Control::choice(
        "hours",
        "Hours",
        &[("", "As Windows"), ("12", "12"), ("24", "24")],
    )
}

pub fn align(opts: &Opts) -> Align {
    match opts.get("align") {
        Some("left") => Align::Leading,
        Some("right") => Align::Trailing,
        _ => Align::Center,
    }
}

/// A font of the user's, or the design's own.
pub fn face(opts: &Opts, family: &str, size: f32, weight: u16) -> Face {
    let weight = match opts.get("weight") {
        Some("light") => 300,
        Some("regular") => 400,
        Some("bold") => 700,
        _ => weight,
    };
    let family = opts.get("font").filter(|f| !f.is_empty()).unwrap_or(family);
    Face::new(family, size, weight)
}

/// Which of the inks.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    /// The color, so opaque.
    Main(f32),
    /// The second color.
    Mark(f32),
    Is(Color),
}

enum What {
    Text(Rc<Line>, f32, f32),
    Boxes(Vec<Rect>, f32),
    Ring((f32, f32), f32, (f32, f32), f32),
    Circle((f32, f32), f32),
    Hoop((f32, f32), f32, f32),
    Stroke(Vec<(f32, f32)>, f32),
}

/// What a gadget says, laid out: text and shapes, each in one of the inks.
#[derive(Default)]
pub struct Sheet {
    pub w: f32,
    pub h: f32,
    marks: Vec<(What, Tone)>,
}

/// The room around a sheet that has something behind it.
pub const PAD: f32 = 22.0;

impl Sheet {
    pub fn new(w: f32, h: f32) -> Self {
        Self {
            w,
            h,
            marks: Vec::new(),
        }
    }

    /// Text standing on the baseline `y`, with its left edge, middle or right edge at `x`.
    /// Returns how wide it is.
    pub fn text(
        &mut self,
        kit: &Kit,
        s: &str,
        f: &Face,
        (x, y): (f32, f32),
        align: Align,
        tone: Tone,
    ) -> f32 {
        let Some(l) = kit.line(s, f) else { return 0.0 };
        let x = match align {
            Align::Leading => x - l.ink.x,
            Align::Center => x - l.width / 2.0,
            Align::Trailing => x - l.ink.right(),
        };
        let w = l.width;
        self.marks.push((What::Text(l, x, y), tone));
        w
    }

    /// Text of several lines from the top left corner `x`, `y`. Returns how high it is.
    pub fn paragraph(
        &mut self,
        kit: &Kit,
        s: &str,
        f: &Face,
        (x, y): (f32, f32),
        p: Paragraph,
        tone: Tone,
    ) -> f32 {
        let Ok(l) = kit.r.line(s, f, Some(p)) else {
            return 0.0;
        };
        let (h, base) = (l.height, l.baseline);
        self.marks.push((What::Text(Rc::new(l), x, y + base), tone));
        h
    }

    /// A line that is set already, like [`Sheet::text`].
    pub fn line(&mut self, l: Rc<Line>, (x, y): (f32, f32), align: Align, tone: Tone) {
        let x = match align {
            Align::Leading => x - l.ink.x,
            Align::Center => x - l.width / 2.0,
            Align::Trailing => x - l.ink.right(),
        };
        self.marks.push((What::Text(l, x, y), tone));
    }

    /// Puts another sheet's marks on this one.
    pub fn join(&mut self, mut other: Sheet, (x, y): (f32, f32)) {
        other.shift(x, y);
        self.marks.append(&mut other.marks);
    }

    pub fn bar(&mut self, r: Rect, radius: f32, tone: Tone) {
        self.marks.push((What::Boxes(vec![r], radius), tone));
    }

    /// See [`Canvas::ring`].
    pub fn ring(&mut self, mid: (f32, f32), r: f32, span: (f32, f32), width: f32, tone: Tone) {
        self.marks.push((What::Ring(mid, r, span, width), tone));
    }

    pub fn dot(&mut self, mid: (f32, f32), r: f32, tone: Tone) {
        self.marks.push((What::Circle(mid, r), tone));
    }

    pub fn hoop(&mut self, mid: (f32, f32), r: f32, width: f32, tone: Tone) {
        self.marks.push((What::Hoop(mid, r, width), tone));
    }

    pub fn stroke(&mut self, points: Vec<(f32, f32)>, width: f32, tone: Tone) {
        self.marks.push((What::Stroke(points, width), tone));
    }

    /// Moves everything.
    pub fn shift(&mut self, dx: f32, dy: f32) {
        let at = |p: &mut (f32, f32)| *p = (p.0 + dx, p.1 + dy);
        for (w, _) in &mut self.marks {
            match w {
                What::Text(_, x, y) => (*x, *y) = (*x + dx, *y + dy),
                What::Boxes(r, _) => r.iter_mut().for_each(|r| *r = r.offset(dx, dy)),
                What::Ring(m, ..) | What::Circle(m, _) | What::Hoop(m, ..) => at(m),
                What::Stroke(p, _) => p.iter_mut().for_each(at),
            }
        }
    }

    /// Makes room around it, for what is behind it.
    pub fn padded(mut self, by: f32) -> Self {
        self.shift(by, by);
        self.w += 2.0 * by;
        self.h += 2.0 * by;
        self
    }

    /// The same, if there is something behind it.
    pub fn fitted(self, ink: &Ink) -> Self {
        match ink.back {
            Back::None => self,
            _ => self.padded(PAD),
        }
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }

    /// Draws its marks; `paint` says with what, or leaves one out.
    fn paint(&self, c: &mut Canvas<'_>, paint: impl Fn(Tone) -> Option<Paint>) {
        for (w, tone) in &self.marks {
            let Some(p) = paint(*tone) else { continue };
            let flat = match p {
                Paint::Flat(c) => c,
                Paint::Fade { c0, .. } => c0,
            };
            match w {
                What::Text(l, x, y) => c.line_of_text(l, *x, *y, &p),
                What::Boxes(r, radius) => c.fill_round_rects_paint(r, *radius, &p),
                What::Ring(mid, r, span, w) => c.ring(*mid, *r, *span, *w, flat),
                What::Circle(m, r) => {
                    let r = Rect::new(m.0 - r, m.1 - r, 2.0 * r, 2.0 * r);
                    c.fill_round_rects_paint(&[r], r.w / 2.0, &p);
                }
                What::Hoop(m, r, w) => c.stroke_ellipse(m.0, m.1, *r, *r, flat, *w),
                What::Stroke(v, w) => c.stroke(
                    v,
                    flat,
                    Pen {
                        width: *w,
                        round: true,
                        ..Pen::default()
                    },
                ),
            }
        }
    }

    fn inked(&self, ink: &Ink, t: Tone) -> Paint {
        match t {
            Tone::Is(c) => Paint::Flat(c),
            Tone::Mark(a) => Paint::Flat(ink.mark.with_alpha(ink.mark.a * a)),
            Tone::Main(a) => match ink.fade {
                None => Paint::Flat(ink.main()),
                Some(to) => Paint::down(Rect::new(0.0, 0.0, self.w, self.h), ink.main(), to),
            }
            .faded(a),
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>, ink: &Ink) {
        draw_back(c, Rect::new(0.0, 0.0, self.w, self.h), ink.back);
        let as_is = |t: Tone| Some(self.inked(ink, t));
        match ink.shade {
            Shade::None => {}
            Shade::Soft => {
                // Wide and light, and close and dark.
                // What is faint needs it as much as what is not.
                let k = |a: f32| if a > 0.4 { a.sqrt() } else { a };
                let solid = |t: Tone| {
                    Some(match t {
                        Tone::Main(a) | Tone::Mark(a) => Paint::Flat(white(k(a))),
                        Tone::Is(c) => Paint::Flat(c),
                    })
                };
                let (far, near) = match ink.dark && ink.plain {
                    true => (white(0.45), white(0.4)),
                    false => (black(0.5), black(0.55)),
                };
                c.soft(14.0, (0.0, 2.0), far, |c| self.paint(c, solid));
                c.soft(3.5, (0.0, 1.0), near, |c| self.paint(c, solid));
            }
            Shade::Line => {
                let dark = ink.main().resolved();
                let lum = 0.3 * dark.r + 0.59 * dark.g + 0.11 * dark.b;
                let around = if lum > 0.4 { black(0.8) } else { white(0.85) };
                for i in 0..12 {
                    let a = i as f32 / 12.0 * core::f32::consts::TAU;
                    c.moved((a.cos() * 1.3, a.sin() * 1.3), |c| {
                        self.paint(c, |t| {
                            let a = match t {
                                Tone::Main(a) | Tone::Mark(a) => a,
                                Tone::Is(c) => c.a,
                            };
                            Some(Paint::Flat(around.with_alpha(around.a * a * a)))
                        })
                    });
                }
            }
            Shade::Glow => {
                let main = |t: Tone| match t {
                    Tone::Mark(_) => None,
                    t => Some(self.inked(ink, t)),
                };
                let mark = |t: Tone| match t {
                    Tone::Mark(_) => Some(self.inked(ink, t)),
                    _ => None,
                };
                for (blur, a) in [(30.0, 0.55), (10.0, 0.75)] {
                    c.soft(blur, (0.0, 0.0), ink.main().with_alpha(a), |c| {
                        self.paint(c, main)
                    });
                    c.soft(blur, (0.0, 0.0), ink.mark.with_alpha(a), |c| {
                        self.paint(c, mark)
                    });
                }
            }
        }
        self.paint(c, as_is);
    }
}

/// What is behind a gadget of type.
pub fn draw_back(c: &mut Canvas<'_>, r: Rect, back: Back) {
    const RADIUS: f32 = 18.0;
    match back {
        Back::None => {}
        Back::Glass => crate::gadget::card(c, r, RADIUS),
        Back::Dark => {
            shadow(c, r, RADIUS, 22.0, 0.42);
            c.fill_round_rect(r, RADIUS, Color::rgba(16, 17, 21, 0.94));
        }
        Back::Light => {
            shadow(c, r, RADIUS, 22.0, 0.34);
            c.fill_round_rect(r, RADIUS, Color::rgba(248, 248, 250, 0.96));
        }
    }
}

/// A line of text in a [`stack`].
pub struct Row {
    pub text: String,
    /// Text as wide and as high as this is made room for, so that nothing moves when the
    /// text changes ("00:00").
    pub room: Option<&'static str>,
    pub face: Face,
    pub tone: Tone,
    /// Between it and the line above, from baseline to the top of the capital letters.
    pub gap: f32,
}

pub fn row(text: impl Into<String>, face: Face, tone: Tone, gap: f32) -> Row {
    Row {
        text: text.into(),
        room: None,
        face,
        tone,
        gap,
    }
}

impl Row {
    pub fn room(self, room: &'static str) -> Self {
        Self {
            room: Some(room),
            ..self
        }
    }
}

/// How high capital letters and digits are.
pub fn cap(kit: &Kit, f: &Face) -> f32 {
    kit.line("H0", f).map_or(f.size * 0.7, |l| -l.ink.y)
}

/// As much of a line as there is room for.
pub fn fitted(kit: &Kit, s: &str, f: &Face, room: f32) -> Option<Rc<Line>> {
    let l = kit.line(s, f)?;
    if l.width <= room {
        return Some(l);
    }
    let all: Vec<char> = s.chars().collect();
    let cut = |n: usize| {
        let t: String = all[..n].iter().collect();
        format!("{}\u{2026}", t.trim_end())
    };
    // The most characters that fit.
    let (mut fits, mut not) = (0, all.len());
    while not - fits > 1 {
        let n = (fits + not) / 2;
        let wide = kit.r.line(&cut(n), f, None).map_or(0.0, |l| l.width);
        if wide <= room {
            fits = n;
        } else {
            not = n;
        }
    }
    kit.line(&cut(fits), f)
}

/// Lines of text below each other.
pub fn stack(kit: &Kit, rows: &[Row], align: Align) -> Sheet {
    let wide = |r: &Row| {
        let own = kit.line(&r.text, &r.face).map_or(0.0, |l| l.width);
        let room = r.room.and_then(|t| kit.line(t, &r.face));
        room.map_or(own, |l| l.width.max(own)).ceil()
    };
    let w = rows.iter().map(wide).fold(0.0, f32::max);
    let x = match align {
        Align::Leading => 0.0,
        Align::Center => w / 2.0,
        Align::Trailing => w,
    };
    let mut s = Sheet::new(w, 0.0);
    let mut y = 0.0;
    for (i, r) in rows.iter().enumerate() {
        y += cap(kit, &r.face) + if i > 0 { r.gap } else { 0.0 };
        s.text(kit, &r.text, &r.face, (x, y.round()), align, r.tone);
    }
    // Below the last line hang its letters' tails.
    let tail = rows
        .last()
        .and_then(|r| kit.line("gp", &r.face))
        .map_or(0.0, |l| l.ink.bottom().max(0.0));
    s.h = (y + tail).ceil();
    s
}

/// Whether Windows shows hours to 24.
pub fn windows_24h() -> bool {
    String::from_utf16_lossy(&clock::at(2024, 1, 1, 13, 0).time_short()).contains("13")
}

/// The time in pieces to be set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pieces {
    pub hour: String,
    pub minute: String,
    pub second: String,
    /// "AM", "PM", or nothing.
    pub half: &'static str,
}

/// `opts` says whether hours go to 12 or 24, and whether they have two digits.
pub fn pieces(opts: &Opts, (h, m, s): (u16, u16, u16)) -> Pieces {
    let to24 = match opts.get("hours") {
        Some("12") => false,
        Some("24") => true,
        _ => windows_24h(),
    };
    let shown = match (to24, h % 12) {
        (true, _) => h,
        (false, 0) => 12,
        (false, n) => n,
    };
    let two = opts.is_on("zero", to24);
    Pieces {
        hour: if two {
            format!("{shown:02}")
        } else {
            shown.to_string()
        },
        minute: format!("{m:02}"),
        second: format!("{s:02}"),
        half: match (to24, h < 12) {
            (true, _) => "",
            (false, true) => "AM",
            (false, false) => "PM",
        },
    }
}

pub fn picture(t: &LocalTime, what: &str) -> String {
    String::from_utf16_lossy(&t.date_picture(what))
}

/// Puts a clock's timer to the next second, or minute. False when nobody can see it: then it
/// looks again now and then.
pub fn arm_clock(cx: &mut Cx<'_>, timer: usize, seconds: bool) {
    /// How often it looks whether it can be seen again, while it cannot.
    const COVERED_MS: u32 = 10_000;
    if !seconds {
        cx.set_paused(false);
        if !cx.shared.display_on.get() {
            return cx.win.kill_timer(timer); // until it is on again
        }
        return cx
            .win
            .set_timer(timer, clock::now().ms_until_next_minute() + 20);
    }
    let seen = cx.seen();
    cx.set_paused(seen != Seen::Yes);
    match seen {
        Seen::Yes => cx
            .win
            .set_timer(timer, clock::now().ms_until_next_second().max(1) + 5),
        Seen::Covered => cx.win.set_timer(timer, COVERED_MS),
        Seen::Off => cx.win.kill_timer(timer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_read() {
        assert_eq!(parse_color("#ff8000"), Some(Color::rgba(255, 128, 0, 1.0)));
        assert_eq!(parse_color("#ff80"), None);
        assert_eq!(parse_color("blue-ish"), None);
        assert_eq!(parse_color("white"), Some(white(1.0)));
    }

    #[test]
    fn hours_are_the_users() {
        let mut o = Opts::default();
        o.set("hours", "12");
        let p = pieces(&o, (0, 5, 9));
        assert_eq!(
            (p.hour.as_str(), p.minute.as_str(), p.half),
            ("12", "05", "AM")
        );
        o.set("hours", "24");
        let p = pieces(&o, (9, 5, 9));
        assert_eq!((p.hour.as_str(), p.half), ("09", ""));
        o.set_on("zero", false);
        assert_eq!(pieces(&o, (9, 5, 9)).hour, "9");
    }
}
