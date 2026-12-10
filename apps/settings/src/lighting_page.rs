//! Settings > Lighting: the PC's RGB lights. "All devices" at the top (on or off, effect,
//! color, brightness, speed), then a card for each device, which follows all devices, has a
//! look of its own, or is left alone; then the devices that can't be controlled, and why.
//!
//! Devices are looked for on a worker thread that posts [`READY`]. Nothing is sent to a device
//! from here: changes are saved, and the lighting process (`crow_lighting::worker`) applies
//! them. A graphics card is only touched once the user said yes to it: it is among the latter,
//! with a button, until then.

use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crow_lighting::backend::cards;
use crow_lighting::{Config, Effect, Info, Kind, Look, Mode, Offer, Other, Rgb, Survey, worker};
use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::signal::{Signal, wait_any};
use crow_win32::{Win, lamparray};

use crate::lighting_pictures::{bulb, picture};
use crate::page::{Note, Page, READY, Stop};

const PAD: f32 = 18.0;
const GAP: f32 = 8.0;
const TOP_H: f32 = 72.0;
const PILL_H: f32 = 32.0;
const SQUARE: (f32, f32) = (232.0, 132.0);
const HUE_H: f32 = 14.0;
const SWATCH: f32 = 26.0;
const HEAD_H: f32 = 42.0;
/// Where a card's text starts: after the picture.
const TEXT_X: f32 = 88.0;
/// How often a drag is applied while it goes on.
const APPLY_EVERY: Duration = Duration::from_millis(60);
/// A lighting process that was just started reads the settings by itself.
const STARTING: Duration = Duration::from_secs(3);
/// How long the lighting process may take to say how it went with a graphics card.
const CARD_ANSWERS: Duration = Duration::from_secs(8);

const SWATCHES: [Rgb; 8] = [
    Rgb(255, 255, 255),
    Rgb(255, 0, 0),
    Rgb(255, 90, 0),
    Rgb(255, 200, 0),
    Rgb(0, 255, 60),
    Rgb(0, 200, 255),
    Rgb(10, 80, 255),
    Rgb(190, 0, 255),
];

const LEAVE_LABEL: &str = "Leave alone";
const OWN_LABEL: &str = "Its own";
const FOLLOW_LABEL: &str = "Follows all";
const STOP_LABEL: &str = "Stop";
const OFF_LABEL: &str = "Turn it off";
const ON_LABEL: &str = "Turn it back on";

// What can be clicked: for each scope (0 all devices, 1.. the devices) SCOPE ids.
const SCOPE: usize = 64;
const SWITCH: usize = 0;
const EFFECTS: usize = 1;
const HEX: usize = 9;
const COLORS: usize = 10;
const RECENTS: usize = 20;
const FOLLOW: usize = 30;
const OWN: usize = 31;
const LEAVE: usize = 32;
const STOP: usize = 33;
/// A slider or color picker: for dragging, see [`Page::press`].
const DRAG: usize = 40;
// And elsewhere.
const AGAIN: usize = 1 << 20;
const WINDOWS_OFF: usize = AGAIN + 1;
const HELP: usize = 1 << 21;
const OFFER: usize = 1 << 22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    /// Saturation and value.
    Square,
    Hue,
    Brightness,
    Speed,
}

const CONTROLS: [Control; 4] = [
    Control::Square,
    Control::Hue,
    Control::Brightness,
    Control::Speed,
];

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    reason: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
    label: TextStyle,
    value: TextStyle,
    hex: TextStyle,
}

/// What is on the page.
enum Part {
    Head(&'static str),
    Text(&'static str),
    /// The card of a scope: 0 all devices, 1.. the devices.
    Card(usize),
    Control(usize, Control),
    /// A color to choose, and its id.
    Swatch(usize, Rgb),
    /// The text field of a scope's color.
    Hex(usize),
    Switch,
    /// Id, label, whether it is the choice that is on.
    Button(usize, &'static str, bool),
    /// Windows' Dynamic Lighting is on.
    Notice,
    Other(usize),
}

pub struct LightingPage {
    config: Config,
    survey: Option<Survey>,
    /// Windows' Dynamic Lighting was turned off here.
    windows_off: bool,
    looking: Option<(Receiver<Survey>, JoinHandle<()>)>,
    win: Option<Win>,
    dragging: Option<(usize, Control)>,
    /// The hue, saturation and value being chosen: gray and black have no hue of their own.
    picked: Option<(usize, (f32, f32, f32))>,
    /// The color being typed.
    typing: Option<(usize, String)>,
    applied: Instant,
    /// When the lighting process was started from here.
    started: Option<Instant>,
    st: Styles,
    measure: Renderer,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn color(c: Rgb) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

impl LightingPage {
    fn windows_label(&self) -> &'static str {
        if self.windows_off {
            ON_LABEL
        } else {
            OFF_LABEL
        }
    }

    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        Ok(Self {
            config: Config::load(),
            survey: None,
            windows_off: false,
            looking: None,
            win: None,
            dragging: None,
            picked: None,
            typing: None,
            applied: Instant::now(),
            started: None,
            st: Styles {
                head: r.text_style(FONT, 14.0, B, Align::Leading)?,
                title: r.text_style(FONT, 13.5, B, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                reason: r.text_style(FONT, 11.5, N, Align::Leading)?.wrapped()?,
                glyph: r.text_style(FONT_ICONS, 22.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, B, Align::Center)?,
                label: r.text_style(FONT, 12.0, N, Align::Leading)?,
                value: r.text_style(FONT, 12.0, N, Align::Trailing)?,
                hex: r.text_style(FONT, 12.5, N, Align::Leading)?,
            },
            measure: Renderer::new()?,
        })
    }

    fn devices(&self) -> &[Info] {
        self.survey.as_ref().map_or(&[], |s| &s.devices)
    }

    fn others(&self) -> &[Other] {
        self.survey.as_ref().map_or(&[], |s| &s.others)
    }

    fn device(&self, scope: usize) -> Option<&Info> {
        self.devices().get(scope.checked_sub(1)?)
    }

    /// What a scope has of its own to change; `None`: it follows, or is left alone.
    fn look(&self, scope: usize) -> Option<Look> {
        if scope == 0 {
            return Some(self.config.all);
        }
        match self.config.mode(self.device(scope)?) {
            Mode::Own(l) => Some(l),
            _ => None,
        }
    }

    /// Unless it is being done already.
    fn look_for_devices(&mut self) {
        if self.looking.as_ref().is_none_or(|(_, t)| t.is_finished()) {
            self.look_now(None);
        }
    }

    /// Looks for devices; and again when the lighting process has said how it went with a
    /// graphics card, or had time to.
    fn look_now(&mut self, card_answers: Option<Duration>) {
        let Some(win) = self.win else { return };
        // Made before it can be raised.
        let answer = card_answers.and_then(|d| Some((Signal::named(cards::CHANGED).ok()?, d)));
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("lighting-survey".into())
            .spawn(move || {
                let look = || {
                    if tx.send(crow_lighting::survey()).is_ok() {
                        win.post(READY, 0, 0);
                    }
                };
                look();
                if let Some((signal, limit)) = answer {
                    wait_any(&[&signal], Some(limit));
                    look();
                }
            });
        self.looking = spawned.ok().map(|t| (rx, t));
    }

    // Changing things.

    /// Saves and has the lighting process show it.
    fn apply(&mut self) -> Note {
        self.applied = Instant::now();
        if let Err(e) = self.config.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        if worker::tell() || !self.config.on || self.started.is_some_and(|t| t.elapsed() < STARTING)
        {
            return None;
        }
        self.started = Some(Instant::now());
        let program = std::env::current_exe().unwrap_or_default();
        worker::start(&program.to_string_lossy())
            .err()
            .map(|e| (format!("Can't start the lighting: {}", e.message()), true))
    }

    fn change(&mut self, scope: usize, f: impl FnOnce(&mut Look)) {
        let Some(mut look) = self.look(scope) else {
            return;
        };
        f(&mut look);
        match self.device(scope).map(|d| d.id.clone()) {
            None => self.config.all = look,
            Some(id) => self.config.set_mode(&id, Mode::Own(look)),
        }
        // Choosing something is asking to see it.
        self.config.on = true;
    }

    fn choose(&mut self, scope: usize, c: Rgb) -> Note {
        self.typing = None;
        self.change(scope, |l| l.color = c);
        self.config.remember(c);
        self.apply()
    }

    /// The color a scope's picker shows.
    fn hsv(&self, scope: usize, c: Rgb) -> (f32, f32, f32) {
        match self.picked {
            Some((s, (h, sat, v))) if s == scope && Rgb::from_hsv(h, sat, v) == c => (h, sat, v),
            _ => c.hsv(),
        }
    }

    /// The dragged control, which is at `at`, goes to a point.
    fn drag_to(&mut self, at: Rect, x: f32, y: f32) {
        let Some((scope, control)) = self.dragging else {
            return;
        };
        let Some(look) = self.look(scope) else { return };
        let fx = ((x - at.x) / at.w).clamp(0.0, 1.0);
        let fy = ((y - at.y) / at.h).clamp(0.0, 1.0);
        let level = (fx * 100.0).round().clamp(1.0, 100.0) as u8;
        let (h, s, v) = self.hsv(scope, look.color);
        let hsv = match control {
            Control::Brightness => return self.change(scope, |l| l.brightness = level),
            Control::Speed => return self.change(scope, |l| l.speed = level),
            // The far right is red again; stay short of it.
            Control::Hue => (fx.min(0.999), s, v),
            Control::Square => (h, fx, 1.0 - fy),
        };
        self.typing = None;
        self.picked = Some((scope, hsv));
        self.change(scope, |l| l.color = Rgb::from_hsv(hsv.0, hsv.1, hsv.2));
    }

    /// The user says yes to a graphics card (again).
    fn take_on(&mut self, id: &str) -> Note {
        self.config.allow(id, true);
        cards::try_again(id);
        let note = self.apply();
        if note.is_some() {
            return note;
        }
        worker::rescan();
        self.look_now(self.config.on.then_some(CARD_ANSWERS));
        (!self.config.on).then(|| {
            let text =
                "Now turn on \u{201C}All devices\u{201D}: the card shows its first color then";
            (text.to_string(), false)
        })
    }

    // Where things are.

    fn button_w(&self, label: &str) -> f32 {
        (self.measure.measure(&utf16(label), &self.st.button) + 28.0).ceil()
    }

    /// The editor of a look, from `y` on; its height.
    fn lay_out_editor(
        &self,
        scope: usize,
        look: Look,
        (x, y, w): (f32, f32, f32),
        f: &mut impl FnMut(Part, Rect),
    ) -> f32 {
        let id = scope * SCOPE;
        let (mut px, mut py) = (x, y);
        for (i, e) in Effect::ALL.into_iter().enumerate() {
            let pw = self.button_w(e.label());
            if px > x && px + pw > x + w {
                px = x;
                py += PILL_H + 6.0;
            }
            let on = look.effect == e && (scope > 0 || self.config.on);
            let at = Rect::new(px, py, pw, PILL_H);
            f(Part::Button(id + EFFECTS + i, e.label(), on), at);
            px += pw + 6.0;
        }
        let top = py + PILL_H + 16.0;
        if look.effect == Effect::Dark {
            return top - y;
        }
        let (mut sx, mut bottom) = (x, top);
        if look.effect.has_color() {
            let square = Rect::new(x, top, SQUARE.0, SQUARE.1);
            f(Part::Control(scope, Control::Square), square);
            let hue = Rect::new(x, square.bottom() + 12.0, SQUARE.0, HUE_H);
            f(Part::Control(scope, Control::Hue), hue);
            let cx = square.right() + 22.0;
            let step = SWATCH + 11.0;
            let grid = |i: usize, dx: f32, y: f32| {
                let (col, row) = ((i % 4) as f32, (i / 4) as f32);
                Rect::new(cx + dx + col * step, y + row * step, SWATCH, SWATCH)
            };
            f(Part::Hex(scope), Rect::new(cx, top, 137.0, 34.0));
            for (i, c) in SWATCHES.into_iter().enumerate() {
                let at = grid(i, 0.0, top + 48.0);
                f(Part::Swatch(id + COLORS + i, c), at);
            }
            if !self.config.recent.is_empty() {
                f(
                    Part::Text("Recent"),
                    Rect::new(cx + 166.0, top, 140.0, 34.0),
                );
            }
            for (i, c) in self.config.recent.iter().take(8).enumerate() {
                let at = grid(i, 166.0, top + 48.0);
                f(Part::Swatch(id + RECENTS + i, *c), at);
            }
            sx = cx + 166.0 + 4.0 * step + 10.0;
            bottom = hue.bottom() + 4.0;
        }
        // The sliders beside the colors, or below where there is no room.
        let mut sy = top;
        if x + w - sx < 160.0 {
            (sx, sy) = (x, bottom + 14.0);
        }
        let sw = (x + w - sx).min(300.0);
        let moves = look.effect.moves().then_some(Control::Speed);
        for c in [Some(Control::Brightness), moves].into_iter().flatten() {
            f(Part::Control(scope, c), Rect::new(sx, sy + 28.0, sw, 6.0));
            sy += 50.0;
        }
        bottom.max(sy) - y
    }

    /// Calls `f` with each part and where it goes, backgrounds first; the height of all.
    fn lay_out(&self, area: Rect, f: &mut impl FnMut(Part, Rect)) -> f32 {
        let inner = area.w - 2.0 * PAD;
        let mut y = area.y;
        let card = |y: f32, h: f32| Rect::new(area.x, y, area.w, h);
        // A card's height is known once what is on it is laid out.
        let editor_h =
            |scope, look| self.lay_out_editor(scope, look, (0.0, 0.0, inner), &mut |_, _| ());

        let h = TOP_H + editor_h(0, self.config.all) + PAD;
        f(Part::Card(0), card(y, h));
        let x = area.right() - PAD - 44.0;
        f(
            Part::Switch,
            Rect::new(x, y + (TOP_H - 22.0) / 2.0, 44.0, 22.0),
        );
        let at = (area.x + PAD, y + TOP_H, inner);
        self.lay_out_editor(0, self.config.all, at, f);
        y += h + GAP;

        if self.windows_off || self.devices().iter().any(|d| d.windows_too) {
            let r = card(y, 64.0);
            f(Part::Notice, r);
            let label = self.windows_label();
            let w = self.button_w(label);
            let at = Rect::new(r.right() - PAD - w, y + 16.0, w, PILL_H);
            f(Part::Button(WINDOWS_OFF, label, false), at);
            y += r.h + GAP;
        }

        f(
            Part::Head("Devices"),
            Rect::new(area.x + 2.0, y, 300.0, HEAD_H),
        );
        let w = self.button_w("Look again");
        let at = Rect::new(area.right() - w, y + 5.0, w, PILL_H);
        f(Part::Button(AGAIN, "Look again", false), at);
        y += HEAD_H;
        if self.devices().is_empty() {
            let text = match &self.survey {
                None => "Looking for lights\u{2026}",
                Some(_) => "No lights that can be controlled were found.",
            };
            f(Part::Text(text), Rect::new(area.x + 2.0, y, area.w, 30.0));
            y += 38.0;
        }
        for (i, d) in self.devices().iter().enumerate() {
            let scope = i + 1;
            let top = if d.note.is_empty() {
                TOP_H
            } else {
                TOP_H + 12.0
            };
            let look = self.look(scope);
            let h = top + look.map_or(0.0, |l| editor_h(scope, l) + PAD);
            f(Part::Card(scope), card(y, h));
            let mode = self.config.mode(d);
            let choices = [
                (LEAVE, LEAVE_LABEL, mode == Mode::Leave),
                (OWN, OWN_LABEL, matches!(mode, Mode::Own(_))),
                (FOLLOW, FOLLOW_LABEL, mode == Mode::Follow),
            ];
            let stop = d.consent.then_some((STOP, STOP_LABEL, false));
            let mut x = area.right() - PAD;
            for (id, label, on) in choices.into_iter().chain(stop) {
                let w = self.button_w(label);
                x -= w;
                let at = Rect::new(x, y + (top - PILL_H) / 2.0, w, PILL_H);
                f(Part::Button(scope * SCOPE + id, label, on), at);
                x -= 6.0;
            }
            if let Some(l) = look {
                self.lay_out_editor(scope, l, (area.x + PAD, y + top, inner), f);
            }
            y += h + GAP;
        }

        if !self.others().is_empty() {
            let at = Rect::new(area.x + 2.0, y + 2.0, area.w, HEAD_H);
            f(Part::Head("Connected, but not controllable yet"), at);
            y += HEAD_H + 2.0;
        }
        for (i, o) in self.others().iter().enumerate() {
            let r = card(y, 76.0);
            f(Part::Other(i), r);
            if let Some((id, label)) = button_of(o) {
                let w = self.button_w(label);
                let at = Rect::new(r.right() - PAD - w, y + 22.0, w, PILL_H);
                f(Part::Button(id + i, label, false), at);
            }
            y += r.h + GAP;
        }
        y - area.y
    }

    // Drawing.

    /// A card's background, title and the line under it, up to its buttons.
    fn draw_text(&self, c: &mut Canvas<'_>, r: Rect, title: &str, sub: &str, buttons: &[&str]) {
        let x = r.x + TEXT_X;
        let w = self.text_w(r, buttons);
        let at = Rect::new(x, r.y, w, 22.0);
        c.text(&utf16(title), &self.st.title, at, TEXT);
        c.text(
            &utf16(sub),
            &self.st.sub,
            Rect::new(x, r.y + 22.0, w, 18.0),
            MUTED,
        );
    }

    /// The room for a card's text beside its buttons.
    fn text_w(&self, card: Rect, buttons: &[&str]) -> f32 {
        let taken: f32 = buttons.iter().map(|l| self.button_w(l) + 6.0).sum();
        (card.w - TEXT_X - PAD - taken - 8.0).max(0.0)
    }

    fn draw_card(&self, c: &mut Canvas<'_>, scope: usize, r: Rect) {
        c.fill_round_rect(r, 12.0, CARD);
        let pic = Rect::new(r.x + PAD, r.y + 16.0, 56.0, 40.0);
        let text = r.offset(0.0, 15.0);
        let Some(d) = self.device(scope) else {
            let led = |d: &&Info| self.config.mode(d) != Mode::Leave;
            let sub = match (self.config.on, self.devices().iter().filter(led).count()) {
                (false, _) => "Off: the lights do what they do without CrowShell".into(),
                (true, 0) => "On".into(),
                (true, 1) => "On: CrowShell sets the lights of 1 device".into(),
                (true, n) => format!("On: CrowShell sets the lights of {n} devices"),
            };
            let look = self.config.on.then_some(self.config.all);
            bulb(c, &self.st.glyph, pic, look.map(worker::resolved));
            return self.draw_text(c, text, "All devices", &sub, &["........"]);
        };
        let look = self.config.look(d).map(worker::resolved);
        picture(c, &self.st.glyph, d.kind, pic, look);
        let lights = match d.lights.len() {
            0 => "lights not counted yet".into(),
            1 => "1 light".into(),
            n => format!("{n} lights"),
        };
        let sub = format!("{} \u{B7} {lights} \u{B7} {}", kind_name(d.kind), d.via);
        let all = [LEAVE_LABEL, OWN_LABEL, FOLLOW_LABEL, STOP_LABEL];
        let buttons = &all[..if d.consent { 4 } else { 3 }];
        self.draw_text(c, text, &d.name, &sub, buttons);
        if !d.note.is_empty() {
            let w = self.text_w(r, buttons);
            let at = Rect::new(r.x + TEXT_X, r.y + 55.0, w, 18.0);
            c.text(&utf16(&d.note), &self.st.sub, at, FAINT);
        }
    }

    fn draw_other(&self, c: &mut Canvas<'_>, o: &Other, r: Rect) {
        c.fill_round_rect(r, 12.0, CARD);
        let pic = Rect::new(r.x + PAD, r.y + 18.0, 56.0, 40.0);
        picture(c, &self.st.glyph, o.kind, pic, None);
        let w = match button_of(o) {
            Some((_, label)) => self.text_w(r, &[label]),
            None => self.text_w(r, &[]),
        };
        let x = r.x + TEXT_X;
        c.text(
            &utf16(&o.name),
            &self.st.title,
            Rect::new(x, r.y + 10.0, w, 22.0),
            TEXT,
        );
        let at = Rect::new(x, r.y + 33.0, w, 36.0);
        c.text(&utf16(&o.reason), &self.st.reason, at, MUTED);
    }

    fn draw_control(&self, c: &mut Canvas<'_>, scope: usize, control: Control, r: Rect) {
        let Some(look) = self.look(scope) else { return };
        let (h, s, v) = self.hsv(scope, look.color);
        let knob = |c: &mut Canvas<'_>, x: f32, y: f32, fill: Color| {
            c.fill_ellipse(x, y, 8.0, 8.0, fill);
            c.stroke_ellipse(x, y, 8.0, 8.0, TEXT, 2.5);
            c.stroke_ellipse(x, y, 9.5, 9.5, Color::rgba(0, 0, 0, 0.45), 1.0);
        };
        match control {
            Control::Square => {
                let full = color(Rgb::from_hsv(h, 1.0, 1.0));
                let white = Color::rgba(255, 255, 255, 1.0);
                c.fill_round_rects_linear(&[r], 6.0, (r.x, r.y), (r.right(), r.y), white, full);
                let black = Color::rgba(0, 0, 0, 1.0);
                c.fill_round_rect_vgradient(r, 6.0, black.with_alpha(0.0), black);
                knob(c, r.x + s * r.w, r.y + (1.0 - v) * r.h, color(look.color));
            }
            Control::Hue => {
                let w = r.w / 6.0;
                for i in 0..6 {
                    let x = r.x + i as f32 * w;
                    // A hair wider, so no gaps show.
                    let part = Rect::new(x, r.y, if i < 5 { w + 1.0 } else { w }, r.h);
                    let at = |k: i32| color(Rgb::from_hsv(k as f32 / 6.0, 1.0, 1.0));
                    let (from, to) = ((x, r.y), (x + w, r.y));
                    c.fill_round_rects_linear(&[part], 0.0, from, to, at(i), at(i + 1));
                }
                let full = color(Rgb::from_hsv(h, 1.0, 1.0));
                knob(c, r.x + h * r.w, r.y + r.h / 2.0, full);
            }
            Control::Brightness | Control::Speed => {
                let (label, v) = match control {
                    Control::Speed => ("Speed", look.speed),
                    _ => ("Brightness", look.brightness),
                };
                let text = Rect::new(r.x, r.y - 28.0, r.w, 20.0);
                c.text(&utf16(label), &self.st.label, text, MUTED);
                c.text(&utf16(&format!("{v} %")), &self.st.value, text, TEXT);
                c.fill_round_rect(r, 3.0, Color::rgba(255, 255, 255, 0.14));
                let x = r.x + f32::from(v) / 100.0 * r.w;
                let dim = scope == 0 && !self.config.on;
                let fill = if dim { MUTED } else { ACCENT };
                c.fill_round_rect(Rect::new(r.x, r.y, x - r.x, r.h), 3.0, fill);
                c.fill_ellipse(x, r.y + 3.0, 8.0, 8.0, TEXT);
                c.stroke_ellipse(x, r.y + 3.0, 8.0, 8.0, fill, 2.0);
            }
        }
    }

    fn draw_hex(&self, c: &mut Canvas<'_>, scope: usize, r: Rect) {
        let Some(look) = self.look(scope) else { return };
        let typing = self.typing.as_ref().filter(|(s, _)| *s == scope);
        c.fill_round_rect(r, 8.0, Color::rgba(0, 0, 0, 0.28));
        let line = match typing {
            Some(_) => ACCENT,
            None => Color::rgba(255, 255, 255, 0.14),
        };
        c.stroke_round_rect(r, 8.0, line, 1.0);
        let chip = Rect::new(r.x + 7.0, r.y + 7.0, 20.0, 20.0);
        c.fill_round_rect(chip, 5.0, color(look.color));
        let text = match typing {
            Some((_, t)) => format!("#{t}|"),
            None => look.color.hex(),
        };
        let at = Rect::new(r.x + 36.0, r.y, r.w - 42.0, r.h);
        c.text(&utf16(&text), &self.st.hex, at, TEXT);
    }
}

/// The button of a device that isn't controlled: what kind of id it has, and its label.
fn button_of(o: &Other) -> Option<(usize, &'static str)> {
    match (&o.offer, o.help) {
        (Some(offer), _) => Some((OFFER, offer.label)),
        (None, Some((label, _))) => Some((HELP, label)),
        (None, None) => None,
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Keyboard => "Keyboard",
        Kind::Mouse => "Mouse",
        Kind::Mousepad => "Mousepad",
        Kind::Headset => "Headset",
        Kind::Memory => "Memory",
        Kind::Motherboard => "Motherboard",
        Kind::Gpu => "Graphics card",
        Kind::Cooler => "Cooler",
        Kind::Strip => "Light strip",
        Kind::Case => "Case",
        Kind::Mixer => "Mixer",
        Kind::Controller => "Controller",
        Kind::Other => "Lights",
    }
}

impl Page for LightingPage {
    fn window(&mut self, win: Win) {
        self.win = Some(win);
        self.look_for_devices();
    }

    fn refresh(&mut self) {
        self.config = Config::load();
        self.look_for_devices();
    }

    fn settle(&mut self) {
        self.survey = Some(crow_lighting::survey());
        // CROWSHELL_SNAPSHOT_LIGHTING: "demo" turns lighting on and adds made-up devices;
        // an effect's name turns it on with that effect. Nothing is saved or sent.
        if let Ok(v) = std::env::var("CROWSHELL_SNAPSHOT_LIGHTING") {
            match Effect::from_key(&v) {
                None => self.demo(),
                Some(e) => {
                    self.config.on = true;
                    self.config.all.effect = e;
                }
            }
        }
    }

    fn woke(&mut self) -> Note {
        // What is sent last says how things are.
        let s = self.looking.as_ref()?.0.try_iter().last()?;
        // The lighting process should know of a device that wasn't there before, too.
        let ids = |s: &Survey| -> Vec<String> { s.devices.iter().map(|d| d.id.clone()).collect() };
        if self.survey.as_ref().is_some_and(|o| ids(o) != ids(&s)) {
            worker::rescan();
        }
        self.survey = Some(s);
        None
    }

    fn height(&self, area: Rect) -> f32 {
        self.lay_out(area, &mut |_, _| ()) + 8.0
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let all = self.stops(area);
        let found = all.iter().rfind(|(_, r)| r.contains(x, y));
        found.map(|f| f.0)
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let mut found = Vec::new();
        self.lay_out(area, &mut |part, r| {
            let (id, dx, dy) = match part {
                Part::Button(id, ..) | Part::Swatch(id, _) => (id, 0.0, 0.0),
                Part::Hex(scope) => (scope * SCOPE + HEX, 0.0, 0.0),
                Part::Switch => (SWITCH, 8.0, 8.0),
                Part::Control(scope, c) => {
                    let n = CONTROLS.iter().position(|o| *o == c).unwrap_or(0);
                    // Easier to take hold of than they are big.
                    let (dx, dy) = match c {
                        Control::Square => (6.0, 5.0),
                        Control::Hue => (8.0, 6.0),
                        _ => (10.0, 12.0),
                    };
                    (scope * SCOPE + DRAG + n, dx, dy)
                }
                _ => return,
            };
            found.push((id, r.inset(-dx, -dy)));
        });
        found
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let control = |hit: usize| {
            let n = (hit % SCOPE).checked_sub(DRAG)?;
            Some((hit / SCOPE, *CONTROLS.get(n)?))
        };
        let hit = self.hit(area, x, y).filter(|h| *h < AGAIN);
        self.dragging = hit.and_then(control);
        self.drag(area, x, y);
        self.dragging.is_some()
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        let Some(dragged) = self.dragging else { return };
        let mut at = None;
        self.lay_out(area, &mut |part, r| {
            if let Part::Control(scope, c) = part
                && (scope, c) == dragged
            {
                at = Some(r);
            }
        });
        if let Some(r) = at {
            self.drag_to(r, x, y);
        }
        if self.applied.elapsed() > APPLY_EVERY {
            self.apply();
        }
    }

    fn release(&mut self) -> Note {
        let (scope, control) = self.dragging.take()?;
        if matches!(control, Control::Square | Control::Hue)
            && let Some(l) = self.look(scope)
        {
            self.config.remember(l.color);
        }
        self.apply()
    }

    fn click(&mut self, hit: usize, _: Win) -> Note {
        let open = |target: &str| {
            crow_win32::shell::open(target)
                .err()
                .map(|e| (format!("Can't open it: {}", e.message()), true))
        };
        match hit {
            AGAIN => {
                self.survey = None;
                self.look_now(None);
                worker::rescan();
                return None;
            }
            WINDOWS_OFF => {
                let on = self.windows_off; // back on
                let r = lamparray::set_windows_lighting(on);
                self.windows_off = r.is_ok() && !on;
                self.look_for_devices();
                // Windows lets go of the lights: what ours should show is sent again.
                worker::rescan();
                return r
                    .err()
                    .map(|e| (format!("Can't change it: {}", e.message()), true));
            }
            h if h >= OFFER => {
                let id = self.others().get(h - OFFER)?.offer.as_ref()?.id.clone();
                return self.take_on(&id);
            }
            h if h >= HELP => {
                let (_, page) = self.others().get(h - HELP)?.help?;
                return open(page);
            }
            _ => {}
        }
        let (scope, what) = (hit / SCOPE, hit % SCOPE);
        self.typing = None;
        match what {
            SWITCH => {
                self.config.on = !self.config.on;
                self.apply()
            }
            FOLLOW | OWN | LEAVE => {
                let d = self.device(scope)?;
                let (id, now) = (d.id.clone(), self.config.mode(d));
                let mode = match (what, now) {
                    (FOLLOW, _) => Mode::Follow,
                    (LEAVE, _) => Mode::Leave,
                    (_, Mode::Own(l)) => Mode::Own(l),
                    _ => Mode::Own(self.config.all),
                };
                self.config.set_mode(&id, mode);
                self.apply()
            }
            STOP => {
                let id = self.device(scope)?.id.clone();
                self.config.allow(&id, false);
                let note = self.apply();
                self.look_now(None);
                note
            }
            HEX => {
                let c = self.look(scope)?.color.hex();
                self.typing = Some((scope, c.trim_start_matches('#').to_string()));
                None
            }
            w if (EFFECTS..EFFECTS + Effect::ALL.len()).contains(&w) => {
                self.change(scope, |l| l.effect = Effect::ALL[w - EFFECTS]);
                self.apply()
            }
            w if (COLORS..COLORS + SWATCHES.len()).contains(&w) => {
                self.choose(scope, SWATCHES[w - COLORS])
            }
            w if (RECENTS..FOLLOW).contains(&w) => {
                let c = *self.config.recent.get(w - RECENTS)?;
                self.choose(scope, c)
            }
            _ => None,
        }
    }

    fn pasted(&mut self, text: &str) {
        if let (Some((scope, _)), Some(c)) = (&self.typing, Rgb::parse(text.trim())) {
            self.choose(*scope, c);
        }
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let (scope, text) = self.typing.as_mut()?;
        let scope = *scope;
        let whole = match c {
            '\u{8}' => {
                text.pop();
                None
            }
            '\u{1b}' => {
                self.typing = None;
                None
            }
            '\r' => Rgb::parse(&self.typing.take().map_or(String::new(), |t| t.1)),
            c if c.is_ascii_hexdigit() => {
                // Typing over the color that was there.
                if text.len() >= 6 {
                    text.clear();
                }
                text.push(c.to_ascii_lowercase());
                Rgb::parse(text).filter(|_| text.len() == 6)
            }
            _ => None,
        };
        if let Some(c) = whole {
            return Some(self.choose(scope, c));
        }
        Some(None)
    }

    fn draw(&self, c: &mut Canvas<'_>, _: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        self.lay_out(area, &mut |part, r| {
            // A slider's label is above it.
            if r.bottom() < view.y || r.y - 30.0 > view.bottom() {
                return;
            }
            match part {
                Part::Head(t) => c.text(&utf16(t), &self.st.head, r, TEXT),
                Part::Text(t) => c.text(&utf16(t), &self.st.label, r, MUTED),
                Part::Card(scope) => self.draw_card(c, scope, r),
                Part::Other(i) => self.draw_other(c, &self.others()[i], r),
                Part::Control(scope, control) => self.draw_control(c, scope, control, r),
                Part::Hex(scope) => self.draw_hex(c, scope, r),
                Part::Notice => {
                    c.fill_round_rect(r, 12.0, CARD);
                    let icon = Rect::new(r.x + PAD, r.y, 56.0, r.h);
                    c.text(&utf16("\u{E946}"), &self.st.glyph, icon, MUTED);
                    let (title, sub) = if self.windows_off {
                        (
                            "Windows' Dynamic Lighting is off",
                            "Only CrowShell sets these lights now",
                        )
                    } else {
                        (
                            "Windows' Dynamic Lighting is on",
                            "It sets these lights too: if colors jump back, turn it off",
                        )
                    };
                    let label = self.windows_label();
                    self.draw_text(c, r.offset(0.0, 12.0), title, sub, &[label]);
                }
                Part::Switch => {
                    let on = self.config.on;
                    let off = Color::rgba(255, 255, 255, 0.16);
                    c.fill_round_rect(r, 11.0, if on { ACCENT } else { off });
                    let x = if on { r.right() - 11.0 } else { r.x + 11.0 };
                    c.fill_ellipse(x, r.y + 11.0, 8.0, 8.0, TEXT);
                }
                Part::Button(id, label, on) => {
                    let fill = match (on, hover == Some(id)) {
                        (true, _) => SELECTED,
                        (_, true) => CARD_HOVER,
                        _ => CARD,
                    };
                    c.fill_round_rect(r, 8.0, fill);
                    c.text(&utf16(label), &self.st.button, r, TEXT);
                }
                Part::Swatch(id, rgb) => {
                    c.fill_round_rect(r, 8.0, color(rgb));
                    let (line, w) = match hover == Some(id) {
                        true => (TEXT, 2.0),
                        false => (Color::rgba(255, 255, 255, 0.22), 1.0),
                    };
                    c.stroke_round_rect(r, 8.0, line, w);
                }
            }
        });
    }
}

impl LightingPage {
    /// Made-up devices and settings for snapshots and tests.
    fn demo(&mut self) {
        let info = |id: &str, name: &str, kind, n: u16, via: &'static str| Info {
            id: id.into(),
            name: name.into(),
            kind,
            lights: (0..n).map(|i| f32::from(i) / f32::from(n)).collect(),
            via,
            note: String::new(),
            windows_too: false,
            consent: false,
        };
        let lamps = "Windows' lighting standard (HID LampArray)";
        let mut devices = [
            info("k", "Example keyboard", Kind::Keyboard, 104, lamps),
            info("m", "Example mouse", Kind::Mouse, 3, lamps),
            info("r", "Example memory", Kind::Memory, 16, "OpenRGB"),
            info(
                "g",
                "Example graphics card",
                Kind::Gpu,
                22,
                "NVIDIA's driver (I2C)",
            ),
            info("c", "Example cooler", Kind::Cooler, 12, "OpenRGB"),
            info("s", "Example strip", Kind::Strip, 60, "OpenRGB"),
            info("h", "Example headset", Kind::Headset, 2, "Razer Chroma"),
            info("p", "Example mousepad", Kind::Mousepad, 15, lamps),
            info("a", "Example case", Kind::Case, 24, "OpenRGB"),
            info("b", "Example board", Kind::Motherboard, 8, lamps),
            info("x", "GoXLR", Kind::Mixer, 1, "GoXLR Utility"),
            info("o", "Example lamp", Kind::Other, 1, lamps),
        ];
        devices[3].consent = true;
        devices[3].note =
            "Nothing is saved in the card: after a restart CrowShell sets it again".into();
        let other = |name: &str, reason: &str, label| Other {
            name: name.into(),
            kind: Kind::Gpu,
            reason: reason.into(),
            help: None,
            offer: Some(Offer {
                label,
                id: "gpu-demo".into(),
            }),
        };
        self.survey = Some(Survey {
            devices: devices.into(),
            others: vec![
                other(
                    "Another graphics card",
                    "CrowShell can set its lights through NVIDIA's driver, over the card's own \
                     inner wiring (I2C). It only sends colors, and saves nothing in the card",
                    "Control this card's lights",
                ),
                other(
                    "A third graphics card",
                    "CrowShell left its lights alone: its lighting chip, AUMA0-E6K5-9999, is one \
                     that isn't known",
                    "Try again",
                ),
            ],
        });
        self.config = Config::default();
        self.config.on = true;
        self.config.all.effect = Effect::Wave;
        self.config.all.color = Rgb(255, 60, 140);
        for c in [Rgb(0, 200, 120), Rgb(255, 140, 0), Rgb(255, 60, 140)] {
            self.config.remember(c);
        }
        let own = |effect| {
            Mode::Own(Look {
                effect,
                ..Look::default()
            })
        };
        self.config.set_mode("k", own(Effect::Rainbow));
        self.config.set_mode("m", own(Effect::Dark));
        self.config.allow("g", true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(248.0, 92.0, 904.0, 624.0);

    fn page() -> LightingPage {
        let mut p = LightingPage::new(&Renderer::new().unwrap()).unwrap();
        p.demo();
        p
    }

    fn find(p: &LightingPage, scope: usize, control: Control) -> Rect {
        let mut at = None;
        p.lay_out(AREA, &mut |part, r| {
            if let Part::Control(s, c) = part
                && (s, c) == (scope, control)
            {
                at = Some(r);
            }
        });
        at.expect("on the page")
    }

    #[test]
    fn everything_can_be_clicked() {
        let p = page();
        let mut seen = Vec::new();
        p.lay_out(AREA, &mut |part, r| {
            let id = match part {
                Part::Button(id, ..) | Part::Swatch(id, _) => id,
                Part::Hex(scope) => scope * SCOPE + HEX,
                Part::Switch => SWITCH,
                _ => return,
            };
            assert!(!seen.contains(&id), "{id} twice");
            seen.push(id);
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            assert_eq!(p.hit(AREA, x, y), Some(id));
            assert!(r.x >= AREA.x && r.right() <= AREA.right(), "{id} outside");
        });
        assert!(seen.len() > 40);
        assert!(p.height(AREA) > AREA.h);
    }

    #[test]
    fn dragging_the_picker() {
        let mut p = page();
        let square = find(&p, 0, Control::Square);
        p.dragging = Some((0, Control::Square));
        p.drag_to(square, square.right(), square.y);
        let (h, s, v) = p.config.all.color.hsv();
        assert!((h - 0.931).abs() < 0.01 && s > 0.99 && v > 0.99, "{h}");
        // Down to black and up again keeps the hue.
        p.drag_to(square, square.right(), square.bottom() + 50.0);
        assert_eq!(p.config.all.color, Rgb(0, 0, 0));
        p.drag_to(square, square.right(), square.y);
        assert!((p.config.all.color.hsv().0 - h).abs() < 0.01);
        let hue = find(&p, 0, Control::Hue);
        p.dragging = Some((0, Control::Hue));
        p.drag_to(hue, hue.x + hue.w / 3.0, hue.y);
        assert_eq!(p.config.all.color, Rgb(0, 255, 0));
        let speed = find(&p, 0, Control::Speed);
        p.dragging = Some((0, Control::Speed));
        p.drag_to(speed, speed.x - 10.0, speed.y);
        assert_eq!(p.config.all.speed, 1);
    }

    #[test]
    fn devices_of_their_own() {
        let mut p = page();
        let (keyboard, strip) = (1, 6);
        assert_eq!(p.look(strip), None);
        p.change(strip, |l| l.speed = 9); // nothing of its own to change
        assert_eq!(p.look(strip), None);
        p.change(keyboard, |l| l.speed = 9);
        assert_eq!(p.look(keyboard).unwrap().speed, 9);
        assert_eq!(p.look(0).unwrap().speed, 50);
    }

    #[test]
    fn typing_a_color() {
        let mut p = page();
        assert!(p.typed('a').is_none());
        p.typing = Some((0, "ff3c8c".into()));
        for c in "12Zab".chars() {
            p.typed(c);
        }
        assert_eq!(p.typing.as_ref().unwrap().1, "12ab");
        p.typed('\u{8}');
        assert_eq!(p.typing.as_ref().unwrap().1, "12a");
        p.typed('\u{1b}');
        assert!(p.typing.is_none());
    }
}
