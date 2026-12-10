//! Settings > Personalization: light or dark mode for apps and for Windows, transparency, the
//! accent color, and the wallpaper (a grid of Windows' wallpapers and the current wallpaper's
//! folder; a click applies it to every monitor).

use crow_render::{Align, Canvas, Color, Image, Pixels, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FONT, MUTED, TEXT};
use crow_win32::personalize::{self, Switch, Theme, ThemeFile};

use crate::page::Act;

const GAP: f32 = 10.0;
const HEAD: f32 = 34.0;
const ROW_H: f32 = 64.0;
const PREVIEW_H: f32 = 180.0;
const TILE_W: f32 = 170.0;
const TILE_H: f32 = 100.0;

pub const LINKS: [(&str, Act); 3] = [
    ("Aero-glass", Act::Go(crate::SEC_GLASS)),
    ("Night light", Act::Go(crate::SEC_NIGHT)),
    ("Fonts", Act::Go(crate::SEC_FONTS)),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// (switch, on)
    Mode(Switch, bool),
    Transparency,
    Wallpaper(usize),
    /// One of the themes.
    Use(usize),
    Link(usize),
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    pill: TextStyle,
    button: TextStyle,
}

pub struct PersonalPage {
    theme: Theme,
    current: Option<String>,
    current_img: Option<Image>,
    choices: Vec<(String, Option<Image>)>,
    themes: Vec<ThemeFile>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn thumb(r: &Renderer, path: &str, px: u32) -> Option<Image> {
    let b = crow_win32::files::thumbnail(path, px)?;
    r.image_from_pixels(
        &Pixels {
            width: b.width,
            height: b.height,
            data: b.data,
        },
        96.0,
    )
    .ok()
}

impl PersonalPage {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let current = crow_win32::monitor::primary()
            .and_then(|m| crow_win32::wallpaper::for_monitor(m.monitor).ok())
            .and_then(|w| w.path);
        let px = crow_win32::dpi::to_px(TILE_W, crow_win32::dpi::system_dpi()) as u32;
        let choices = personalize::wallpaper_choices(current.as_deref(), 18)
            .into_iter()
            .map(|p| {
                let img = thumb(r, &p, px);
                (p, img)
            })
            .collect();
        let big = crow_win32::dpi::to_px(PREVIEW_H * 1.8, crow_win32::dpi::system_dpi()) as u32;
        Ok(Self {
            theme: personalize::theme(),
            current_img: current.as_deref().and_then(|p| thumb(r, p, big)),
            current,
            choices,
            themes: personalize::themes(),
            st: Styles {
                head: r.text_style(FONT, 13.0, S, Align::Leading)?,
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                pill: r.text_style(FONT, 12.0, S, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        })
    }

    pub fn refresh(&mut self) {
        self.theme = personalize::theme();
    }

    fn preview_rect(area: Rect) -> Rect {
        Rect::new(area.x, area.y, area.w, PREVIEW_H)
    }

    fn mode_row(area: Rect, i: usize) -> Rect {
        let y = area.y + PREVIEW_H + GAP + HEAD + i as f32 * (ROW_H + 6.0);
        Rect::new(area.x, y, area.w, ROW_H)
    }

    fn pills(row: Rect) -> [(bool, Rect); 2] {
        let w = 80.0;
        let x = row.right() - 14.0 - 2.0 * w - 4.0;
        let y = row.y + (ROW_H - 30.0) / 2.0;
        [
            (true, Rect::new(x, y, w, 30.0)),
            (false, Rect::new(x + w + 4.0, y, w, 30.0)),
        ]
    }

    fn switch_rect(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    fn grid_y(area: Rect) -> f32 {
        Self::mode_row(area, 3).y + HEAD
    }

    fn tiles(&self, area: Rect) -> Vec<Rect> {
        let cols = ((area.w + GAP) / (TILE_W + GAP)).floor().max(1.0) as usize;
        let tw = (area.w - GAP * (cols - 1) as f32) / cols as f32;
        let th = tw * TILE_H / TILE_W;
        let y0 = Self::grid_y(area);
        (0..self.choices.len())
            .map(|i| {
                let (row, col) = (i / cols, i % cols);
                Rect::new(
                    area.x + col as f32 * (tw + GAP),
                    y0 + row as f32 * (th + GAP),
                    tw,
                    th,
                )
            })
            .collect()
    }

    /// Where the heading of the themes is.
    fn themes_y(&self, area: Rect) -> f32 {
        self.tiles(area)
            .last()
            .map_or(Self::grid_y(area), |r| r.bottom())
            + GAP
    }

    /// Buttons, three to a line, under `y`.
    fn lines(area: Rect, y: f32, n: usize) -> Vec<Rect> {
        let w = (area.w - 16.0) / 3.0;
        (0..n)
            .map(|i| {
                let (row, col) = ((i / 3) as f32, (i % 3) as f32);
                Rect::new(area.x + col * (w + 8.0), y + row * 48.0, w, 40.0)
            })
            .collect()
    }

    fn theme_buttons(&self, area: Rect) -> Vec<Rect> {
        Self::lines(area, self.themes_y(area) + HEAD, self.themes.len())
    }

    fn links(&self, area: Rect) -> Vec<Rect> {
        let themes = self.theme_buttons(area);
        let y = themes.last().map_or(self.themes_y(area), |r| r.bottom()) + HEAD;
        Self::lines(area, y, LINKS.len())
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        self.links(area).last().map_or(0.0, |r| r.bottom()) + 16.0 - area.y
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        for (i, s) in [Switch::AppsLight, Switch::SystemLight]
            .into_iter()
            .enumerate()
        {
            if let Some((on, _)) = Self::pills(Self::mode_row(area, i))
                .into_iter()
                .find(|(_, r)| r.contains(x, y))
            {
                return Some(Hit::Mode(s, on));
            }
        }
        if Self::mode_row(area, 2).contains(x, y) {
            return Some(Hit::Transparency);
        }
        if let Some(i) = self.tiles(area).iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Wallpaper(i));
        }
        let themes = self.theme_buttons(area);
        if let Some(i) = themes.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Use(i));
        }
        self.links(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    /// The wallpaper is `path` now.
    fn show(&mut self, r: &Renderer, path: String) {
        let dpi = crow_win32::dpi::system_dpi();
        let big = crow_win32::dpi::to_px(PREVIEW_H * 1.8, dpi) as u32;
        self.current_img = thumb(r, &path, big);
        self.current = Some(path);
    }

    /// Applies a click; returns (message, is error).
    pub fn apply(&mut self, hit: Hit, r: &Renderer) -> Option<(String, bool)> {
        let res = match hit {
            Hit::Mode(s, light) => personalize::set(s, light),
            Hit::Transparency => personalize::set(Switch::Transparency, !self.theme.transparency),
            Hit::Wallpaper(i) => {
                let p = self.choices.get(i)?.0.clone();
                let res = crow_win32::wallpaper::set_all(&p);
                if res.is_ok() {
                    self.show(r, p);
                }
                res
            }
            Hit::Use(i) => {
                let t = self.themes.get(i)?.clone();
                let res = personalize::apply(&t);
                if let (Ok(()), Some(w)) = (&res, t.wallpaper) {
                    self.show(r, w);
                }
                res
            }
            Hit::Link(_) => Ok(()),
        };
        self.refresh();
        res.err()
            .map(|e| (format!("Can't change it: {}", e.message()), true))
    }

    pub fn draw(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        // Preview: the wallpaper, with the accent color and the mode.
        let p = Self::preview_rect(area);
        c.fill_round_rect(p, 14.0, CARD);
        let pic = Rect::new(
            p.x + 14.0,
            p.y + 14.0,
            (p.h - 28.0) * 16.0 / 9.0,
            p.h - 28.0,
        );
        match &self.current_img {
            Some(img) => c.fill_round_rect_image_cover(img, pic, 10.0),
            None => c.fill_round_rect(pic, 10.0, Color::rgba(0, 0, 0, 0.3)),
        }
        let tx = pic.right() + 20.0;
        let tw = p.right() - tx - 16.0;
        c.text(
            &utf16("Wallpaper"),
            &self.st.title,
            Rect::new(tx, p.y + 18.0, tw, 22.0),
            TEXT,
        );
        let name = self
            .current
            .as_deref()
            .and_then(|c| std::path::Path::new(c).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Solid color".into());
        c.text(
            &utf16(&name),
            &self.st.sub,
            Rect::new(tx, p.y + 42.0, tw, 18.0),
            MUTED,
        );
        c.text(
            &utf16("Accent color"),
            &self.st.title,
            Rect::new(tx, p.y + 80.0, tw, 22.0),
            TEXT,
        );
        if let Some((r, g, b)) = self.theme.accent {
            c.fill_round_rect(
                Rect::new(tx, p.y + 108.0, 40.0, 40.0),
                10.0,
                Color::rgba(r, g, b, 1.0),
            );
            c.text(
                &utf16(&format!("#{r:02X}{g:02X}{b:02X}")),
                &self.st.sub,
                Rect::new(tx + 52.0, p.y + 108.0, tw - 52.0, 40.0),
                MUTED,
            );
        }

        // Modes and transparency.
        let y = area.y + PREVIEW_H + GAP;
        c.text(
            &utf16("Colors"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        let rows = [
            (
                "App mode",
                "Light or dark windows for apps",
                Switch::AppsLight,
                self.theme.apps_light,
            ),
            (
                "Windows mode",
                "Taskbar, Start and system surfaces",
                Switch::SystemLight,
                self.theme.system_light,
            ),
        ];
        for (i, (title, sub, s, light)) in rows.iter().enumerate() {
            let row = Self::mode_row(area, i);
            c.fill_round_rect(row, 12.0, CARD);
            c.text(
                &utf16(title),
                &self.st.title,
                Rect::new(row.x + 18.0, row.y + 12.0, row.w - 220.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(sub),
                &self.st.sub,
                Rect::new(row.x + 18.0, row.y + 34.0, row.w - 220.0, 18.0),
                MUTED,
            );
            for (on_light, r) in Self::pills(row) {
                let active = *light == on_light;
                let bg = if active {
                    ACCENT
                } else if hover == Some(Hit::Mode(*s, on_light)) {
                    CARD_HOVER
                } else {
                    Color::rgba(255, 255, 255, 0.06)
                };
                c.fill_round_rect(r, 8.0, bg);
                c.text(
                    &utf16(if on_light { "Light" } else { "Dark" }),
                    &self.st.pill,
                    r,
                    if active { TEXT } else { MUTED },
                );
            }
        }
        let row = Self::mode_row(area, 2);
        c.fill_round_rect(
            row,
            12.0,
            if hover == Some(Hit::Transparency) {
                CARD_HOVER
            } else {
                CARD
            },
        );
        c.text(
            &utf16("Transparency effects"),
            &self.st.title,
            Rect::new(row.x + 18.0, row.y + 12.0, row.w - 100.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16("See-through windows and surfaces"),
            &self.st.sub,
            Rect::new(row.x + 18.0, row.y + 34.0, row.w - 100.0, 18.0),
            MUTED,
        );
        let sw = Self::switch_rect(row);
        let on = self.theme.transparency;
        c.fill_round_rect(
            sw,
            11.0,
            if on {
                ACCENT
            } else {
                Color::rgba(255, 255, 255, 0.16)
            },
        );
        c.fill_ellipse(
            if on { sw.right() - 11.0 } else { sw.x + 11.0 },
            sw.y + 11.0,
            8.0,
            8.0,
            TEXT,
        );

        // Wallpapers.
        let y = Self::grid_y(area) - HEAD;
        c.text(
            &utf16("Choose a wallpaper"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );
        for (i, ((path, img), r)) in self.choices.iter().zip(self.tiles(area)).enumerate() {
            match img {
                Some(img) => c.fill_round_rect_image_cover(img, r, 10.0),
                None => c.fill_round_rect(r, 10.0, CARD),
            }
            let current = self
                .current
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(path));
            if current {
                c.stroke_round_rect(r.inset(1.0, 1.0), 9.0, ACCENT, 3.0);
            } else if hover == Some(Hit::Wallpaper(i)) {
                c.stroke_round_rect(r.inset(1.0, 1.0), 9.0, TEXT, 2.0);
            }
        }
        let y = self.themes_y(area);
        let head = Rect::new(area.x + 4.0, y, area.w, HEAD);
        c.text(&utf16("Themes"), &self.st.head, head, TEXT);
        for (i, (r, t)) in self
            .theme_buttons(area)
            .iter()
            .zip(&self.themes)
            .enumerate()
        {
            let over = hover == Some(Hit::Use(i));
            c.fill_round_rect(*r, 10.0, if over { CARD_HOVER } else { CARD });
            c.text(&utf16(&t.name), &self.st.button, *r, TEXT);
        }
        for (i, r) in self.links(area).iter().enumerate() {
            let bg = if hover == Some(Hit::Link(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*r, 10.0, bg);
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }
    }
}
