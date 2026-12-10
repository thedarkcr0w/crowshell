//! Settings > Aero-glass: on or off, the effect, how strong each part of it is (sliders to
//! drag, or click the number and type), and the color of the tint. Everything shows at once:
//! the dock and the apps are told at each step.

use std::time::{Duration, Instant};

use crow_config::{GlassEffect, Settings};
use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::Win;

use crate::page::{Note, Page};

const ROW_H: f32 = 64.0;
const SLIDER_H: f32 = 54.0;
const HEAD_H: f32 = 40.0;
const GAP: f32 = 6.0;
const SWATCH: f32 = 34.0;
/// While a slider is dragged, the rest of CrowShell follows this often.
const FOLLOW: Duration = Duration::from_millis(60);

type Rgb = (u8, u8, u8);

/// Tint colors to pick from; the first is Windows 7's sky.
const SWATCHES: [Rgb; 9] = [
    (70, 130, 190),
    (10, 60, 110),
    (20, 90, 90),
    (30, 80, 40),
    (110, 30, 40),
    (120, 60, 20),
    (80, 40, 110),
    (0, 0, 0),
    (235, 238, 245),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Slider {
    Dock,
    Windows,
    Shine,
    Grain,
    Hue,
    Saturation,
    Brightness,
}

impl Slider {
    const STRENGTHS: [Slider; 4] = [Slider::Dock, Slider::Windows, Slider::Shine, Slider::Grain];
    const COLORS: [Slider; 3] = [Slider::Hue, Slider::Saturation, Slider::Brightness];

    fn max(self) -> f32 {
        match self {
            Slider::Hue => 360.0,
            _ => 100.0,
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Slider::Hue => "\u{B0}",
            _ => " %",
        }
    }

    fn words(self) -> (&'static str, &'static str) {
        match self {
            Slider::Dock => ("Dock and panels", "How solid their tint is"),
            Slider::Windows => ("Windows", "How solid the tint of app windows is"),
            Slider::Shine => ("Shine", "The light along the top and the edge"),
            Slider::Grain => ("Grain", "The texture of frosted glass"),
            Slider::Hue => ("Hue", ""),
            Slider::Saturation => ("Saturation", ""),
            Slider::Brightness => ("Brightness", ""),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    On(bool),
    Effect(usize),
    /// One of [`TINTS`].
    Tint(usize),
    /// A slider's track, its number, and its reset button.
    Track(Slider),
    Number(Slider),
    Reset(Slider),
    DefaultColor,
    Swatch(usize),
    Hex,
    ResetAll,
}

const EFFECTS: [(&str, GlassEffect, &str); 3] = [
    ("Clear", GlassEffect::Clear, "You see straight through"),
    (
        "Blurry",
        GlassEffect::Blurry,
        "What is behind is blurred, as in Windows 7",
    ),
    (
        "Frosted",
        GlassEffect::Frosted,
        "Blurred behind milky, grainy glass",
    ),
];

/// The quick choices of tint, for the dock and the windows at once.
const TINTS: [(&str, u8); 5] = [
    ("Lightest", 20),
    ("Light", 35),
    ("Medium", 50),
    ("Dark", 65),
    ("Darkest", 80),
];

pub struct GlassPage {
    s: Settings,
    /// The color as the three sliders have it, so that gray keeps its hue.
    hsv: (f32, f32, f32),
    dragging: Option<Slider>,
    told: Instant,
    /// What is typed into: a number or the color's code.
    typing: Option<(Hit, String)>,
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    button: TextStyle,
    glyph: TextStyle,
    small_glyph: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn hsv(c: Rgb) -> (f32, f32, f32) {
    let (r, g, b) = (c.0 as f32, c.1 as f32, c.2 as f32);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = match d {
        0.0 => 0.0,
        _ if max == r => 60.0 * ((g - b) / d).rem_euclid(6.0),
        _ if max == g => 60.0 * ((b - r) / d + 2.0),
        _ => 60.0 * ((r - g) / d + 4.0),
    };
    let s = if max == 0.0 { 0.0 } else { 100.0 * d / max };
    (h, s, max / 2.55)
}

fn rgb((h, s, v): (f32, f32, f32)) -> Rgb {
    let part = |n: f32| {
        let k = (n + h / 60.0).rem_euclid(6.0);
        let f = v / 100.0 * (1.0 - s / 100.0 * k.min(4.0 - k).clamp(0.0, 1.0));
        (f * 255.0).round() as u8
    };
    (part(5.0), part(3.0), part(1.0))
}

fn color(c: Rgb) -> Color {
    Color::rgba(c.0, c.1, c.2, 1.0)
}

impl GlassPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        let mut p = Self {
            s: Settings::load(),
            hsv: (0.0, 0.0, 0.0),
            dragging: None,
            told: Instant::now(),
            typing: None,
            head: r.text_style(FONT, 12.5, B, Align::Leading)?,
            title: r.text_style(FONT, 13.0, B, Align::Leading)?,
            sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
            button: r.text_style(FONT, 12.0, B, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 18.0, N, Align::Center)?,
            small_glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
        };
        p.hsv = hsv(p.tint());
        Ok(p)
    }

    /// The tint's color now, the effect's own when none was chosen.
    fn tint(&self) -> Rgb {
        self.s.glass_color.unwrap_or(match self.s.glass_effect {
            GlassEffect::Frosted => crow_render::glass::FROSTED_TINT,
            _ => crow_render::glass::TINT,
        })
    }

    fn sliders(&self) -> impl Iterator<Item = Slider> {
        let frosted = self.s.glass_effect == GlassEffect::Frosted;
        Slider::STRENGTHS
            .into_iter()
            .filter(move |s| frosted || *s != Slider::Grain)
    }

    fn value(&self, s: Slider) -> f32 {
        match s {
            Slider::Dock => self.s.glass_tint as f32,
            Slider::Windows => self.s.glass_window_tint as f32,
            Slider::Shine => self.s.glass_shine as f32,
            Slider::Grain => self.s.glass_grain as f32,
            Slider::Hue => self.hsv.0,
            Slider::Saturation => self.hsv.1,
            Slider::Brightness => self.hsv.2,
        }
    }

    fn set_value(&mut self, s: Slider, v: f32) {
        let v = v.clamp(0.0, s.max()).round();
        let n = v as u8;
        match s {
            Slider::Dock => self.s.glass_tint = n,
            Slider::Windows => self.s.glass_window_tint = n,
            Slider::Shine => self.s.glass_shine = n,
            Slider::Grain => self.s.glass_grain = n,
            Slider::Hue | Slider::Saturation | Slider::Brightness => {
                match s {
                    Slider::Hue => self.hsv.0 = v,
                    Slider::Saturation => self.hsv.1 = v,
                    _ => self.hsv.2 = v,
                }
                self.s.glass_color = Some(rgb(self.hsv));
            }
        }
        self.s.aero_glass = true; // so the choice can be seen
    }

    fn set_color(&mut self, c: Option<Rgb>) {
        self.s.glass_color = c;
        self.s.aero_glass = true;
        self.hsv = hsv(self.tint());
    }

    /// Puts the glass settings into the file (others may have changed theirs since) and tells
    /// everyone.
    fn save(&mut self) -> Note {
        let mut s = Settings::load();
        s.aero_glass = self.s.aero_glass;
        s.glass_effect = self.s.glass_effect;
        s.glass_tint = self.s.glass_tint;
        s.glass_window_tint = self.s.glass_window_tint;
        s.glass_shine = self.s.glass_shine;
        s.glass_grain = self.s.glass_grain;
        s.glass_color = self.s.glass_color;
        self.told = Instant::now();
        if let Err(e) = s.save() {
            return Some((format!("Can't save: {e}"), true));
        }
        crate::tell_dock();
        None
    }

    /// Takes what was typed.
    fn done_typing(&mut self) {
        let Some((at, text)) = self.typing.take() else {
            return;
        };
        match at {
            Hit::Number(s) => match text.parse::<f32>() {
                Ok(v) => self.set_value(s, v),
                Err(_) => return,
            },
            Hit::Hex => match crow_config::parse_color(&text) {
                Some(c) => self.set_color(Some(c)),
                None => return,
            },
            _ => return,
        }
        let _ = self.save();
    }

    // --- where things are -------------------------------------------------------------------

    fn card(area: Rect, y: f32, h: f32) -> Rect {
        Rect::new(area.x, area.y + y, area.w, h)
    }

    fn strengths_y() -> f32 {
        3.0 * (ROW_H + GAP) + HEAD_H
    }

    fn slider_card(&self, area: Rect, s: Slider) -> Rect {
        let y = match Slider::COLORS.iter().position(|c| *c == s) {
            Some(i) => self.color_y() + ROW_H + GAP + i as f32 * (SLIDER_H + GAP),
            None => {
                let i = Slider::STRENGTHS.iter().position(|c| *c == s).unwrap_or(0);
                Self::strengths_y() + i as f32 * (SLIDER_H + GAP)
            }
        };
        Self::card(area, y, SLIDER_H)
    }

    fn color_y(&self) -> f32 {
        Self::strengths_y() + self.sliders().count() as f32 * (SLIDER_H + GAP) + HEAD_H
    }

    fn color_card(&self, area: Rect) -> Rect {
        Self::card(area, self.color_y(), ROW_H)
    }

    fn reset_all(&self, area: Rect) -> Rect {
        let y = self.color_y() + ROW_H + GAP + 3.0 * (SLIDER_H + GAP) + 10.0;
        Rect::new(area.x, area.y + y, 220.0, 36.0)
    }

    fn reset_rect(card: Rect) -> Rect {
        Rect::new(
            card.right() - 44.0,
            card.y + (card.h - 30.0) / 2.0,
            30.0,
            30.0,
        )
    }

    fn number_rect(card: Rect) -> Rect {
        Rect::new(
            card.right() - 120.0,
            card.y + (card.h - 32.0) / 2.0,
            68.0,
            32.0,
        )
    }

    fn track(card: Rect) -> Rect {
        let x = card.x + (card.w * 0.32).clamp(120.0, 270.0);
        let w = (card.right() - 140.0 - x).max(40.0);
        Rect::new(x, card.y + card.h / 2.0 - 3.0, w, 6.0)
    }

    /// Buttons at the right of a row, from the right.
    fn buttons(card: Rect, n: usize) -> Vec<Rect> {
        // In a small window the text of the row gets its share.
        let w = ((card.w - 58.0 - 16.0 - 120.0) / n as f32 - 8.0).clamp(60.0, 84.0);
        let x0 = card.right() - 16.0 - n as f32 * (w + 8.0) + 8.0;
        (0..n)
            .map(|i| Rect::new(x0 + i as f32 * (w + 8.0), card.y + 16.0, w, 32.0))
            .collect()
    }

    fn swatches(&self, area: Rect) -> Vec<Rect> {
        let card = self.color_card(area);
        let room = (card.w - 60.0 - 96.0 - 112.0) / SWATCHES.len() as f32;
        let step = room.clamp(SWATCH * 0.7, SWATCH + 10.0);
        let size = SWATCH.min(step - 4.0);
        (0..SWATCHES.len())
            .map(|i| {
                let x = card.x + 122.0 + i as f32 * step;
                Rect::new(x, card.y + (ROW_H - size) / 2.0, size, size)
            })
            .collect()
    }

    fn default_rect(&self, area: Rect) -> Rect {
        let card = self.color_card(area);
        Rect::new(card.x + 16.0, card.y + 15.0, 92.0, 34.0)
    }

    fn hex_rect(&self, area: Rect) -> Rect {
        let card = self.color_card(area);
        Rect::new(card.right() - 112.0, card.y + 15.0, 96.0, 34.0)
    }

    fn places(&self, area: Rect) -> Vec<(Hit, Rect)> {
        let mut v = Vec::new();
        let on = Self::buttons(Self::card(area, 0.0, ROW_H), 2);
        v.push((Hit::On(true), on[0]));
        v.push((Hit::On(false), on[1]));
        let fx = Self::buttons(Self::card(area, ROW_H + GAP, ROW_H), EFFECTS.len());
        v.extend(fx.into_iter().enumerate().map(|(i, r)| (Hit::Effect(i), r)));
        let tints = Self::buttons(Self::card(area, 2.0 * (ROW_H + GAP), ROW_H), TINTS.len());
        v.extend(
            tints
                .into_iter()
                .enumerate()
                .map(|(i, r)| (Hit::Tint(i), r)),
        );
        for s in self.sliders().chain(Slider::COLORS) {
            let card = self.slider_card(area, s);
            v.push((Hit::Track(s), Self::track(card).inset(-10.0, -14.0)));
            v.push((Hit::Number(s), Self::number_rect(card)));
            if !Slider::COLORS.contains(&s) {
                v.push((Hit::Reset(s), Self::reset_rect(card)));
            }
        }
        v.push((Hit::DefaultColor, self.default_rect(area)));
        let colors = self.swatches(area).into_iter().enumerate();
        v.extend(colors.map(|(i, r)| (Hit::Swatch(i), r)));
        v.push((Hit::Hex, self.hex_rect(area)));
        v.push((Hit::ResetAll, self.reset_all(area)));
        v
    }

    // --- drawing ----------------------------------------------------------------------------

    /// A row of `n` buttons.
    fn row(&self, c: &mut Canvas<'_>, r: Rect, n: usize, glyph: u16, (title, sub): (&str, &str)) {
        c.fill_round_rect(r, 12.0, CARD);
        c.text(
            &[glyph],
            &self.glyph,
            Rect::new(r.x + 14.0, r.y, 32.0, r.h),
            TEXT,
        );
        let x = r.x + 58.0;
        let w = (Self::buttons(r, n)[0].x - 10.0 - x).max(0.0);
        let line = |y: f32, h: f32| Rect::new(x, r.y + y, w, h);
        c.text(&utf16(title), &self.title, line(12.0, 21.0), TEXT);
        c.text(&utf16(sub), &self.sub, line(33.0, 18.0), MUTED);
    }

    fn pill(&self, c: &mut Canvas<'_>, r: Rect, label: &str, on: bool, lit: bool) {
        let fill = match (on, lit) {
            (true, _) => SELECTED,
            (_, true) => CARD_HOVER,
            _ => CARD,
        };
        c.fill_round_rect(r, 8.0, fill);
        c.text(&utf16(label), &self.button, r, TEXT);
    }

    /// A box that can be typed into: its text, or what is being typed.
    fn field(&self, c: &mut Canvas<'_>, r: Rect, hit: Hit, text: &str, lit: bool) {
        let typed = self.typing.as_ref().filter(|(h, _)| *h == hit);
        c.fill_round_rect(r, 7.0, if lit { CARD_HOVER } else { CARD });
        let edge = if typed.is_some() { ACCENT } else { BORDER };
        c.stroke_round_rect(r.inset(0.5, 0.5), 6.5, edge, 1.0);
        let shown = typed.map_or(text.to_string(), |(_, t)| format!("{t}|"));
        c.text(&utf16(&shown), &self.button, r, TEXT);
    }

    fn draw_slider(&self, c: &mut Canvas<'_>, area: Rect, s: Slider, hover: Option<Hit>) {
        let card = self.slider_card(area, s);
        c.fill_round_rect(card, 12.0, CARD);
        let (title, sub) = s.words();
        let t = Self::track(card);
        let w = t.x - card.x - 34.0;
        if sub.is_empty() {
            let at = Rect::new(card.x + 18.0, card.y, w, card.h);
            c.text(&utf16(title), &self.title, at, TEXT);
        } else {
            let line = |y: f32, h: f32| Rect::new(card.x + 18.0, card.y + y, w, h);
            c.text(&utf16(title), &self.title, line(8.0, 20.0), TEXT);
            c.text(&utf16(sub), &self.sub, line(28.0, 17.0), MUTED);
        }
        let v = self.value(s);
        let x = t.x + t.w * v / s.max();
        match s {
            Slider::Hue => {
                let part = t.w / 6.0;
                for i in 0..6 {
                    let at = |k: i32| color(rgb((60.0 * k as f32, 100.0, 100.0)));
                    let r = Rect::new(t.x + i as f32 * part, t.y, part + 0.5, t.h);
                    let ends = ((r.x, r.y), (r.x + part, r.y));
                    c.fill_round_rects_linear(&[r], 0.0, ends.0, ends.1, at(i), at(i + 1));
                }
            }
            Slider::Saturation | Slider::Brightness => {
                let (h, sat, val) = self.hsv;
                let (a, b) = match s {
                    Slider::Saturation => ((h, 0.0, val.max(35.0)), (h, 100.0, val.max(35.0))),
                    _ => ((h, sat, 0.0), (h, sat, 100.0)),
                };
                let ends = ((t.x, t.y), (t.right(), t.y));
                c.fill_round_rects_linear(&[t], 3.0, ends.0, ends.1, color(rgb(a)), color(rgb(b)));
            }
            _ => {
                c.fill_round_rect(t, 3.0, Color::rgba(255, 255, 255, 0.16));
                c.fill_round_rect(Rect::new(t.x, t.y, x - t.x, t.h), 3.0, ACCENT);
            }
        }
        let big = self.dragging == Some(s) || hover == Some(Hit::Track(s));
        let r = if big { 10.0 } else { 8.5 };
        c.fill_ellipse(x, t.y + 3.0, r + 1.0, r + 1.0, Color::rgba(0, 0, 0, 0.35));
        c.fill_ellipse(x, t.y + 3.0, r, r, TEXT);
        let hit = Hit::Number(s);
        let text = format!("{v:.0}{}", s.unit());
        self.field(c, Self::number_rect(card), hit, &text, hover == Some(hit));
        if !Slider::COLORS.contains(&s) && v != default(s) {
            let r = Self::reset_rect(card);
            if hover == Some(Hit::Reset(s)) {
                c.fill_round_rect(r, 7.0, CARD_HOVER);
            }
            c.text(&[0xE7A7], &self.small_glyph, r, MUTED);
        }
    }
}

/// What a slider is at when nothing was changed.
fn default(s: Slider) -> f32 {
    let d = Settings::default();
    match s {
        Slider::Dock => d.glass_tint as f32,
        Slider::Windows => d.glass_window_tint as f32,
        Slider::Shine => d.glass_shine as f32,
        Slider::Grain => d.glass_grain as f32,
        _ => 0.0,
    }
}

impl Page for GlassPage {
    fn refresh(&mut self) {
        if self.dragging.is_none() && self.typing.is_none() {
            self.s = Settings::load();
            if rgb(self.hsv) != self.tint() {
                self.hsv = hsv(self.tint());
            }
        }
    }

    fn height(&self, area: Rect) -> f32 {
        self.reset_all(area).bottom() + 16.0 - area.y
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.places(area).iter().position(|(_, r)| r.contains(x, y))
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let at = self.hit(area, x, y).map(|i| self.places(area)[i].0);
        let Some(Hit::Track(s)) = at else {
            return false;
        };
        self.done_typing();
        self.dragging = Some(s);
        self.drag(area, x, y);
        true
    }

    fn drag(&mut self, area: Rect, x: f32, _: f32) {
        let Some(s) = self.dragging else { return };
        let t = Self::track(self.slider_card(area, s));
        let before = self.value(s);
        self.set_value(s, (x - t.x) / t.w * s.max());
        if self.value(s) != before && self.told.elapsed() >= FOLLOW {
            let _ = self.save();
        }
    }

    fn release(&mut self) -> Note {
        self.dragging.take()?;
        self.save()
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        let Hit::Track(s) = self.places(area).get(hit)?.0 else {
            return None;
        };
        self.set_value(s, self.value(s) + by * s.max());
        Some(self.save())
    }

    fn click(&mut self, hit: usize, _: Win) -> Note {
        // Where things are does not depend on the area, only which they are.
        let hit = self.places(Rect::new(0.0, 0.0, 800.0, 600.0)).get(hit)?.0;
        self.done_typing();
        match hit {
            Hit::On(on) => self.s.aero_glass = on,
            Hit::Effect(i) => {
                self.s.glass_effect = EFFECTS[i].1;
                self.s.aero_glass = true;
                self.hsv = hsv(self.tint());
            }
            Hit::Tint(i) => {
                self.set_value(Slider::Dock, TINTS[i].1 as f32);
                self.set_value(Slider::Windows, TINTS[i].1 as f32);
            }
            Hit::Track(_) => return None,
            Hit::Number(_) | Hit::Hex => {
                self.typing = Some((hit, String::new()));
                return None;
            }
            Hit::Reset(s) => self.set_value(s, default(s)),
            Hit::DefaultColor => self.set_color(None),
            Hit::Swatch(i) => self.set_color(Some(SWATCHES[i])),
            Hit::ResetAll => {
                let on = self.s.aero_glass;
                let d = Settings::default();
                self.s.glass_effect = d.glass_effect;
                for s in Slider::STRENGTHS {
                    self.set_value(s, default(s));
                }
                self.set_color(None);
                self.s.aero_glass = on;
            }
        }
        self.save()
    }

    fn typed(&mut self, ch: char) -> Option<Note> {
        let (at, text) = self.typing.as_mut()?;
        let hex = *at == Hit::Hex;
        match ch {
            '\r' => self.done_typing(),
            '\u{1b}' => self.typing = None,
            '\u{8}' => {
                text.pop();
            }
            '0'..='9' if text.len() < if hex { 6 } else { 3 } => text.push(ch),
            'a'..='f' | 'A'..='F' if hex && text.len() < 6 => text.push(ch.to_ascii_uppercase()),
            _ => {}
        }
        Some(None)
    }

    fn click_away(&mut self) {
        self.done_typing();
    }

    fn draw(&self, c: &mut Canvas<'_>, _: &Renderer, area: Rect, _: Rect, hover: Option<usize>) {
        let places = self.places(area);
        let hover = hover.and_then(|i| places.get(i)).map(|(h, _)| *h);
        let saver = self.s.aero_glass && crow_win32::power::status().saver;
        let about = if saver {
            "Paused while battery saver is on"
        } else {
            "See-through dock, panels, menus and windows"
        };
        let effect = EFFECTS.iter().find(|e| e.1 == self.s.glass_effect);
        let first = Self::card(area, 0.0, ROW_H);
        self.row(c, first, 2, 0xE81E, ("Aero-glass", about));
        let second = Self::card(area, ROW_H + GAP, ROW_H);
        let about = effect.map_or("", |e| e.2);
        self.row(c, second, EFFECTS.len(), 0xE790, ("Effect", about));
        let third = Self::card(area, 2.0 * (ROW_H + GAP), ROW_H);
        let about = "Darker is easier to read";
        self.row(c, third, TINTS.len(), 0xE7B3, ("Tint", about));
        for (h, r) in &places {
            let lit = hover == Some(*h);
            match *h {
                Hit::On(on) => {
                    let label = if on { "On" } else { "Off" };
                    self.pill(c, *r, label, on == self.s.aero_glass, lit);
                }
                Hit::Effect(i) => {
                    let on = self.s.aero_glass && EFFECTS[i].1 == self.s.glass_effect;
                    self.pill(c, *r, EFFECTS[i].0, on, lit);
                }
                Hit::Tint(i) => {
                    let (label, n) = TINTS[i];
                    let both = self.s.glass_tint == n && self.s.glass_window_tint == n;
                    self.pill(c, *r, label, self.s.aero_glass && both, lit);
                }
                _ => {}
            }
        }
        let head = |c: &mut Canvas<'_>, t: &str, y: f32| {
            let r = Rect::new(area.x + 2.0, area.y + y - HEAD_H, area.w, HEAD_H - 4.0);
            c.text(&utf16(t), &self.head, r, MUTED);
        };
        head(c, "Strength", Self::strengths_y());
        for s in self.sliders() {
            self.draw_slider(c, area, s, hover);
        }

        head(c, "Color of the tint", self.color_y());
        c.fill_round_rect(self.color_card(area), 12.0, CARD);
        let lit = hover == Some(Hit::DefaultColor);
        let plain = self.s.glass_color.is_none();
        self.pill(c, self.default_rect(area), "Default", plain, lit);
        for (i, r) in self.swatches(area).into_iter().enumerate() {
            c.fill_round_rect(r, 8.0, color(SWATCHES[i]));
            let edge = if self.s.glass_color == Some(SWATCHES[i]) {
                Some((ACCENT, 2.5))
            } else if hover == Some(Hit::Swatch(i)) {
                Some((TEXT, 1.5))
            } else {
                Some((BORDER, 1.0))
            };
            if let Some((e, w)) = edge {
                c.stroke_round_rect(r.inset(w / 2.0, w / 2.0), 8.0 - w / 2.0, e, w);
            }
        }
        let hex = self.hex_rect(area);
        let (r, g, b) = self.tint();
        let text = format!("#{r:02X}{g:02X}{b:02X}");
        self.field(c, hex, Hit::Hex, &text, hover == Some(Hit::Hex));
        for s in Slider::COLORS {
            self.draw_slider(c, area, s, hover);
        }
        let all = self.reset_all(area);
        let lit = hover == Some(Hit::ResetAll);
        self.pill(c, all, "Reset everything to default", false, lit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_survive_the_sliders() {
        for c in SWATCHES {
            assert_eq!(rgb(hsv(c)), c, "{c:?}");
        }
        assert_eq!(rgb((0.0, 100.0, 100.0)), (255, 0, 0));
        assert_eq!(rgb((120.0, 100.0, 100.0)), (0, 255, 0));
        assert_eq!(rgb((360.0, 100.0, 100.0)), (255, 0, 0));
        assert_eq!(hsv((0, 0, 255)), (240.0, 100.0, 100.0));
    }
}
