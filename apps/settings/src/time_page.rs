//! Settings > Date & time: the time and date now, the time zone (with Windows' whole list to
//! pick from) and the automatic daylight saving adjustment (`crow_win32::timezone`). Setting
//! the clock itself needs administrator rights; the link opens Windows Settings for it.

use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, TEXT};
use crow_win32::timezone::{self, Zone};

const ROW_H: f32 = 64.0;
const ZONE_H: f32 = 36.0;
const GAP: f32 = 8.0;
const CLOCK_H: f32 = 110.0;

pub const LINKS: [(&str, &str); 2] = [
    (
        "Set the time in Windows Settings",
        "ms-settings:dateandtime",
    ),
    ("Language & region", "ms-settings:regionlanguage"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    ExpandZones,
    Zone(usize),
    AutoDst,
    Link(usize),
}

struct Styles {
    clock: TextStyle,
    date: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    zone: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct TimePage {
    zones: Vec<Zone>,
    current: Option<(String, bool)>,
    open: bool,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl TimePage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            zones: timezone::zones(),
            current: None,
            open: false,
            st: Styles {
                clock: r.text_style(FONT_DISPLAY, 40.0, S, Align::Leading)?,
                date: r.text_style(FONT, 13.0, N, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                zone: r.text_style(FONT, 12.0, N, Align::Leading)?,
                glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    pub fn refresh(&mut self) {
        self.current = timezone::current();
    }

    fn current_zone(&self) -> Option<&Zone> {
        let key = &self.current.as_ref()?.0;
        self.zones.iter().find(|z| &z.key == key)
    }

    fn clock_rect(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, CLOCK_H)
    }

    fn zone_row(area: Rect) -> Rect {
        Rect::new(area.x, area.y + CLOCK_H + GAP, area.w, ROW_H)
    }

    fn zone_rects(&self, area: Rect) -> Vec<Rect> {
        if !self.open {
            return Vec::new();
        }
        let y0 = Self::zone_row(area).bottom() + 4.0;
        (0..self.zones.len())
            .map(|i| {
                Rect::new(
                    area.x + 12.0,
                    y0 + i as f32 * ZONE_H,
                    area.w - 24.0,
                    ZONE_H - 2.0,
                )
            })
            .collect()
    }

    fn dst_row(&self, area: Rect) -> Rect {
        let y = self
            .zone_rects(area)
            .last()
            .map_or(Self::zone_row(area).bottom(), |r| r.bottom() + 4.0)
            + GAP;
        Rect::new(area.x, y, area.w, ROW_H)
    }

    fn link_rects(&self, area: Rect) -> Vec<Rect> {
        let y = self.dst_row(area).bottom() + 2.0 * GAP;
        let w = (area.w - 8.0) / 2.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    fn switch(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        self.link_rects(area)[0].bottom() + 16.0 - area.y
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        if Self::zone_row(area).contains(x, y) {
            return Some(Hit::ExpandZones);
        }
        if let Some(i) = self.zone_rects(area).iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Zone(i));
        }
        if self.dst_row(area).contains(x, y) {
            return Some(Hit::AutoDst);
        }
        self.link_rects(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    pub fn apply(&mut self, hit: Hit) -> Option<(String, bool)> {
        let err = |e: crow_win32::Error| {
            Some((
                format!("Couldn't change the time zone: {}", e.message()),
                true,
            ))
        };
        match hit {
            Hit::ExpandZones => {
                self.open = !self.open;
                None
            }
            Hit::Zone(i) => {
                let z = self.zones.get(i)?.clone();
                let auto = self.current.as_ref().is_none_or(|c| c.1);
                let r = timezone::set(&z.key, auto);
                self.refresh();
                self.open = false;
                match r {
                    Ok(()) => Some((format!("Time zone: {}", z.display), false)),
                    Err(e) => err(e),
                }
            }
            Hit::AutoDst => {
                let (key, auto) = self.current.clone()?;
                let r = timezone::set(&key, !auto);
                self.refresh();
                r.err().and_then(err)
            }
            Hit::Link(i) => crow_win32::shell::open(LINKS[i].1)
                .err()
                .map(|e| (format!("Can't open it: {}", e.message()), true)),
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        // The time now (as of drawing).
        let k = Self::clock_rect(area);
        c.fill_round_rect(k, 14.0, CARD);
        let now = crow_win32::clock::now();
        c.text(
            &now.time_short(),
            &self.st.clock,
            Rect::new(k.x + 22.0, k.y + 14.0, k.w - 44.0, 52.0),
            TEXT,
        );
        let date = now.date_picture("dddd, MMMM d, yyyy");
        c.text(
            &date,
            &self.st.date,
            Rect::new(k.x + 24.0, k.y + 70.0, k.w - 48.0, 24.0),
            MUTED,
        );

        // Time zone.
        let r = Self::zone_row(area);
        c.fill_round_rect(
            r,
            12.0,
            if hover == Some(Hit::ExpandZones) {
                CARD_HOVER
            } else {
                CARD
            },
        );
        let value = self
            .current_zone()
            .map_or("Not readable".to_string(), |z| z.display.clone());
        c.text(
            &utf16("Time zone"),
            &self.st.title,
            Rect::new(r.x + 18.0, r.y + 12.0, r.w - 80.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16(&value),
            &self.st.sub,
            Rect::new(r.x + 18.0, r.y + 34.0, r.w - 80.0, 18.0),
            MUTED,
        );
        c.text(
            &utf16(if self.open { "\u{E70E}" } else { "\u{E70D}" }),
            &self.st.glyph,
            Rect::new(r.right() - 40.0, r.y, 24.0, r.h),
            MUTED,
        );
        let cur = self.current.as_ref().map(|c| c.0.as_str());
        for (i, (zr, z)) in self.zone_rects(area).iter().zip(&self.zones).enumerate() {
            let on = Some(z.key.as_str()) == cur;
            if on {
                c.fill_round_rect(*zr, 8.0, Color::rgba(10, 132, 255, 0.25));
            } else if hover == Some(Hit::Zone(i)) {
                c.fill_round_rect(*zr, 8.0, CARD_HOVER);
            }
            c.text(
                &utf16(&z.display),
                &self.st.zone,
                Rect::new(zr.x + 12.0, zr.y, zr.w - 24.0, zr.h),
                if on { TEXT } else { MUTED },
            );
        }

        // Daylight saving.
        let d = self.dst_row(area);
        c.fill_round_rect(
            d,
            12.0,
            if hover == Some(Hit::AutoDst) {
                CARD_HOVER
            } else {
                CARD
            },
        );
        let sw = Self::switch(d);
        c.text(
            &utf16("Adjust for daylight saving time automatically"),
            &self.st.title,
            Rect::new(d.x + 18.0, d.y + 12.0, sw.x - d.x - 28.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16("Moves the clock an hour when this zone changes to and from summer time"),
            &self.st.sub,
            Rect::new(d.x + 18.0, d.y + 34.0, sw.x - d.x - 28.0, 18.0),
            MUTED,
        );
        if let Some((_, on)) = &self.current {
            c.fill_round_rect(
                sw,
                11.0,
                if *on {
                    ACCENT
                } else {
                    Color::rgba(255, 255, 255, 0.16)
                },
            );
            let kx = if *on { sw.right() - 11.0 } else { sw.x + 11.0 };
            c.fill_ellipse(kx, sw.y + 11.0, 8.0, 8.0, TEXT);
        }

        for (i, lr) in self.link_rects(area).iter().enumerate() {
            c.fill_round_rect(
                *lr,
                10.0,
                if hover == Some(Hit::Link(i)) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(&utf16(LINKS[i].0), &self.st.button, *lr, TEXT);
        }
    }
}
