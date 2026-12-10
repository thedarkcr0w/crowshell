//! What small app windows (dialogs, property sheets) are made of: text styles, buttons, check
//! boxes and links. Text fields are in [`crate::field`], the window around them in
//! [`crate::view`].
//!
//! Drawing decides where things are: [`Ui::hit`] notes a place and what it is, and the window
//! looks clicks up in the notes of the last frame.

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_win32::{Win, dpi};

pub const VK_DELETE: u16 = 0x2E;
pub const VK_SPACE: u16 = 0x20;

/// Links in text, readable on the dark windows.
pub const LINK: Color = Color::rgba(90, 175, 255, 1.0);

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub struct Styles {
    pub glyph: TextStyle,
    pub glyph_small: TextStyle,
    pub glyph_big: TextStyle,
    pub title: TextStyle,
    pub heading: TextStyle,
    pub strong: TextStyle,
    pub body: TextStyle,
    pub body_r: TextStyle,
    pub body_c: TextStyle,
    pub small: TextStyle,
    pub small_r: TextStyle,
    pub small_c: TextStyle,
    pub wrap: TextStyle,
    pub wrap_small: TextStyle,
    pub wrap_heading: TextStyle,
    pub wrap_c: TextStyle,
    pub mono: TextStyle,
    pub button: TextStyle,
}

impl Styles {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let wrap = |size, align| r.text_style(FONT, size, N, align)?.untrimmed()?.wrapped();
        Ok(Self {
            glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            glyph_big: r.text_style(FONT_ICONS, 28.0, N, Align::Center)?,
            title: r.text_style(FONT_DISPLAY, 20.0, S, Align::Leading)?,
            heading: r.text_style(FONT, 14.5, S, Align::Leading)?,
            strong: r.text_style(FONT, 12.5, S, Align::Leading)?,
            body: r.text_style(FONT, 12.5, N, Align::Leading)?,
            body_r: r.text_style(FONT, 12.5, N, Align::Trailing)?,
            body_c: r.text_style(FONT, 12.5, N, Align::Center)?,
            small: r.text_style(FONT, 11.5, N, Align::Leading)?,
            small_r: r.text_style(FONT, 11.5, N, Align::Trailing)?,
            small_c: r.text_style(FONT, 11.5, N, Align::Center)?,
            wrap: wrap(12.5, Align::Leading)?,
            wrap_small: wrap(11.5, Align::Leading)?,
            wrap_heading: r
                .text_style(FONT, 14.5, S, Align::Leading)?
                .untrimmed()?
                .wrapped()?,
            wrap_c: wrap(12.5, Align::Center)?,
            mono: r.text_style("Cascadia Mono", 11.5, N, Align::Leading)?,
            button: r.text_style(FONT, 12.0, S, Align::Center)?,
        })
    }
}

/// What a view works with when something happens.
pub struct Cx<'a> {
    /// None in a snapshot.
    pub win: Option<Win>,
    pub r: &'a Renderer,
    pub st: &'a Styles,
    /// Where the mouse is, and how big the window is (DIPs).
    pub at: (f32, f32),
    pub size: (f32, f32),
}

impl Cx<'_> {
    /// How many pixels so many DIPs are.
    pub fn px(&self, dips: f32) -> u32 {
        let d = self.win.map_or_else(dpi::system_dpi, Win::dpi);
        dpi::to_px(dips, d).max(16) as u32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Normal,
    Primary,
    Danger,
    /// Chosen (one of several).
    On,
    /// No background until the mouse is over it.
    Quiet,
    /// Cannot be clicked now.
    Off,
}

#[derive(Clone, Debug)]
pub struct Button<I> {
    pub glyph: Option<char>,
    pub label: String,
    pub id: I,
    pub kind: Kind,
}

pub fn button<I>(glyph: Option<char>, label: impl Into<String>, id: I, kind: Kind) -> Button<I> {
    Button {
        glyph,
        label: label.into(),
        id,
        kind,
    }
}

pub struct Ui<'a, 'c, I> {
    pub c: &'a mut Canvas<'c>,
    pub r: &'a Renderer,
    pub st: &'a Styles,
    pub hover: Option<I>,
    hits: &'a mut Vec<(Rect, I)>,
    clip: Option<Rect>,
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(
        x,
        y,
        (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0),
    )
}

impl<'a, 'c, I: Copy + PartialEq> Ui<'a, 'c, I> {
    pub fn new(
        c: &'a mut Canvas<'c>,
        r: &'a Renderer,
        st: &'a Styles,
        hover: Option<I>,
        hits: &'a mut Vec<(Rect, I)>,
    ) -> Self {
        Self {
            c,
            r,
            st,
            hover,
            hits,
            clip: None,
        }
    }

    pub fn size(&self) -> (f32, f32) {
        self.c.size()
    }

    /// Notes that `id` is at `r`; what is noted later lies on top.
    pub fn hit(&mut self, r: Rect, id: I) {
        let r = self.clip.map_or(r, |c| intersect(c, r));
        if r.w > 0.0 && r.h > 0.0 {
            self.hits.push((r, id));
        }
    }

    pub fn hot(&self, id: I) -> bool {
        self.hover == Some(id)
    }

    /// Draws with everything clipped to `r`.
    pub fn clip(&mut self, r: Rect, f: impl FnOnce(&mut Ui<'_, 'c, I>)) {
        let inner = self.clip.map_or(r, |c| intersect(c, r));
        let Ui {
            c,
            r: rend,
            st,
            hover,
            hits,
            ..
        } = self;
        c.clip(r, |c| {
            f(&mut Ui {
                c,
                r: rend,
                st,
                hover: *hover,
                hits,
                clip: Some(inner),
            })
        });
    }

    pub fn text(&mut self, s: &str, style: &TextStyle, r: Rect, color: Color) {
        self.c.text(&utf16(s), style, r, color);
    }

    /// Wrapped text from the top of `r`; returns how high it is.
    pub fn wrapped(&mut self, s: &str, style: &TextStyle, r: Rect, color: Color) -> f32 {
        let t = utf16(s);
        let h = self.r.measure_height(&t, style, r.w).ceil();
        let at = Rect::new(r.x, r.y, r.w, h + 2.0);
        self.c.text(&t, style, at, color);
        h
    }

    pub fn glyph(&mut self, g: char, style: &TextStyle, r: Rect, color: Color) {
        let mut b = [0u16; 2];
        self.c.text(g.encode_utf16(&mut b), style, r, color);
    }

    pub fn width(&self, s: &str, style: &TextStyle) -> f32 {
        self.r.measure(&utf16(s), style)
    }

    /// How wide a button is.
    pub fn button_w(&self, b: &Button<I>) -> f32 {
        let text = if b.label.is_empty() {
            0.0
        } else {
            self.width(&b.label, &self.st.button)
        };
        let glyph = match (b.glyph, b.label.is_empty()) {
            (Some(_), true) => 14.0,
            (Some(_), false) => 22.0,
            (None, _) => 0.0,
        };
        (text + glyph + 24.0).ceil()
    }

    pub fn button(&mut self, r: Rect, b: &Button<I>) {
        let hot = self.hot(b.id) && b.kind != Kind::Off;
        let white = |a| Color::rgba(255, 255, 255, a);
        let bg = match (b.kind, hot) {
            (Kind::Primary | Kind::On, false) => ACCENT.with_alpha(0.75),
            (Kind::Primary | Kind::On, true) => ACCENT,
            (Kind::Danger, false) => RED.with_alpha(0.75),
            (Kind::Danger, true) => RED,
            (Kind::Normal, true) => white(0.14),
            (Kind::Normal, false) => white(0.08),
            (Kind::Quiet, true) => white(0.10),
            (Kind::Quiet, false) => white(0.0),
            (Kind::Off, _) => white(0.04),
        };
        let color = if b.kind == Kind::Off { FAINT } else { TEXT };
        self.c.fill_round_rect(r, 8.0, bg);
        let label = utf16(&b.label);
        match b.glyph {
            None => self.c.text(&label, &self.st.button, r, color),
            Some(g) if b.label.is_empty() => self.glyph(g, &self.st.glyph, r, color),
            Some(g) => {
                let w = self.r.measure(&label, &self.st.button);
                let x = r.x + (r.w - w - 22.0) / 2.0;
                self.glyph(g, &self.st.glyph, Rect::new(x, r.y, 16.0, r.h), color);
                let at = Rect::new(x + 22.0, r.y, w + 2.0, r.h);
                self.c.text(&label, &self.st.button, at, color);
            }
        }
        if b.kind != Kind::Off {
            self.hit(r, b.id);
        }
    }

    /// Buttons in a row ending at `right`; returns where the row starts.
    pub fn buttons_right(&mut self, right: f32, y: f32, h: f32, list: &[Button<I>]) -> f32 {
        let mut x = right;
        for b in list.iter().rev() {
            let w = self.button_w(b).max(72.0);
            self.button(Rect::new(x - w, y, w, h), b);
            x -= w + 8.0;
        }
        x
    }

    /// Buttons in a row starting at `left`; returns where the row ends.
    pub fn buttons_left(&mut self, left: f32, y: f32, h: f32, list: &[Button<I>]) -> f32 {
        let mut x = left;
        for b in list {
            let w = self.button_w(b);
            self.button(Rect::new(x, y, w, h), b);
            x += w + 8.0;
        }
        x
    }

    /// A check box and its label (26 high); `None` is "some of them". Returns where it ends.
    pub fn check(
        &mut self,
        x: f32,
        y: f32,
        label: &str,
        on: Option<bool>,
        enabled: bool,
        id: I,
    ) -> f32 {
        let w = 28.0 + self.width(label, &self.st.body) + 4.0;
        let b = Rect::new(x, y + 4.0, 18.0, 18.0);
        let hot = self.hot(id) && enabled;
        if on == Some(false) {
            let fill = if hot { CARD_HOVER } else { CARD };
            self.c.fill_round_rect(b, 5.0, fill);
            let edge = Color::rgba(255, 255, 255, if enabled { 0.30 } else { 0.12 });
            self.c.stroke_round_rect(b.inset(0.5, 0.5), 4.5, edge, 1.0);
        } else {
            let a = match (enabled, hot) {
                (false, _) => 0.35,
                (true, false) => 0.85,
                (true, true) => 1.0,
            };
            self.c.fill_round_rect(b, 5.0, ACCENT.with_alpha(a));
            let g = if on.is_none() { '\u{E738}' } else { '\u{E73E}' };
            self.glyph(g, &self.st.glyph_small, b, TEXT);
        }
        let color = if enabled { TEXT } else { MUTED };
        self.text(label, &self.st.body, Rect::new(x + 28.0, y, w, 26.0), color);
        if enabled {
            self.hit(Rect::new(x, y, w, 26.0), id);
        }
        x + w
    }

    /// Text that does something when it is clicked; returns where it ends.
    pub fn link(&mut self, x: f32, y: f32, h: f32, label: &str, id: I) -> f32 {
        let w = self.width(label, &self.st.body).ceil() + 2.0;
        let r = Rect::new(x, y, w, h);
        let color = if self.hot(id) { TEXT } else { LINK };
        self.text(label, &self.st.body, r, color);
        self.hit(r, id);
        x + w
    }

    /// The bar along a scrolled list.
    pub fn scrollbar(&mut self, area: Rect, scroll: f32, content: f32) {
        if content <= area.h + 1.0 {
            return;
        }
        let h = (area.h * area.h / content).max(28.0);
        let y = area.y + (area.h - h) * (scroll / (content - area.h)).clamp(0.0, 1.0);
        let r = Rect::new(area.right() - 5.0, y, 3.0, h);
        let color = Color::rgba(255, 255, 255, 0.22);
        self.c.fill_round_rect(r, 1.5, color);
    }

    /// A panel that groups things.
    pub fn card(&mut self, r: Rect) {
        self.c.fill_round_rect(r, 12.0, CARD);
        let edge = r.inset(0.5, 0.5);
        self.c.stroke_round_rect(edge, 11.5, BORDER, 1.0);
    }

    /// A bar that shows how much of something there is.
    pub fn bar(&mut self, r: Rect, part: f32, color: Color) {
        let radius = r.h / 2.0;
        let back = Color::rgba(255, 255, 255, 0.12);
        self.c.fill_round_rect(r, radius, back);
        let w = r.w * part.clamp(0.0, 1.0);
        if w > 0.5 {
            let full = Rect::new(r.x, r.y, w.max(r.h).min(r.w), r.h);
            self.c.fill_round_rect(full, radius, color);
        }
    }
}

/// Pixels as a picture.
pub fn picture(r: &Renderer, b: crow_win32::shell::Bgra) -> Option<Image> {
    let p = crow_render::Pixels {
        width: b.width,
        height: b.height,
        data: b.data,
    };
    r.image_from_pixels(&p, dpi::BASE_DPI as f32).ok()
}

/// Draws a picture in the middle of `r`, as big as fits.
pub fn fit(c: &mut Canvas<'_>, img: &Image, r: Rect) {
    let (w, h) = img.size();
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let s = (r.w / w).min(r.h / h);
    let (w, h) = (w * s, h * s);
    let at = Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h);
    c.photo(img, at, 1.0, false);
}
