//! Settings > Personalization: light or dark mode for apps and for Windows, transparency, the
//! accent color, and the wallpaper: the folders pictures are picked from (Windows' own when
//! there are none), changing by itself (the dock does it: `wallpaper.*` settings), and a grid
//! of the pictures; a click shows one on every monitor.

use crow_config::{Settings, WALLPAPER_SECONDS};
use crow_render::{Align, Canvas, Color, Image, Pixels, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::Win;
use crow_win32::personalize::{self, Switch, Theme, ThemeFile};

use crate::page::Act;

const GAP: f32 = 10.0;
const HEAD: f32 = 34.0;
const ROW_H: f32 = 64.0;
const PREVIEW_H: f32 = 180.0;
/// A folder in the list of folders.
const FOLDER_H: f32 = 40.0;
/// The second line of the rotation card: how often.
const OFTEN_H: f32 = 54.0;
/// Posted when the user chose a folder.
pub const PICKED: u32 = crow_win32::msg::WM_APP + 60;
/// How often the wallpaper may change by itself, in seconds.
const OFTEN: [(&str, u32); 7] = [
    ("10 s", 10),
    ("30 s", 30),
    ("1 min", 60),
    ("5 min", 300),
    ("30 min", 1800),
    ("1 hour", 3600),
    ("1 day", 86_400),
];
const TILE_W: f32 = 170.0;
const TILE_H: f32 = 100.0;

pub const LINKS: [(&str, Act); 6] = [
    ("Desktop", Act::Go(crate::SEC_DESKTOP)),
    ("Lock screen", Act::Go(crate::SEC_LOCK)),
    ("Themes", Act::Go(crate::SEC_THEMES)),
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
    /// Take a folder off the list.
    Folder(usize),
    AddFolder,
    Rotate,
    Shuffle,
    /// One of [`OFTEN`].
    Often(usize),
    /// The box the seconds are typed into.
    Seconds,
    Link(usize),
}

struct Styles {
    head: TextStyle,
    title: TextStyle,
    sub: TextStyle,
    pill: TextStyle,
    button: TextStyle,
    glyph: TextStyle,
}

pub struct PersonalPage {
    settings: Settings,
    /// The seconds being typed.
    typed: Option<String>,
    picked: (
        std::sync::mpsc::Sender<String>,
        std::sync::mpsc::Receiver<String>,
    ),
    /// Wallpaper Engine draws over the wallpaper.
    covered: bool,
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
        let settings = Settings::load();
        let choices = Self::load_choices(r, &settings, current.as_deref(), px);
        let big = crow_win32::dpi::to_px(PREVIEW_H * 1.8, crow_win32::dpi::system_dpi()) as u32;
        Ok(Self {
            typed: None,
            picked: std::sync::mpsc::channel(),
            covered: covered(),
            settings,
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
                glyph: r.text_style(FONT_ICONS, 14.0, N, Align::Center)?,
            },
        })
    }

    /// Lets go of what its pictures keep to be drawn with (the window is minimized).
    pub fn release(&self) {
        let pictures = self.choices.iter().filter_map(|c| c.1.as_ref());
        pictures.chain(&self.current_img).for_each(Image::release);
    }

    fn load_choices(
        r: &Renderer,
        s: &Settings,
        current: Option<&str>,
        px: u32,
    ) -> Vec<(String, Option<Image>)> {
        let paths = if s.wallpaper_folders.is_empty() {
            personalize::wallpaper_choices(current, 18)
        } else {
            personalize::pictures(&s.wallpaper_folders, 48)
        };
        let with_img = |p: String| {
            let img = thumb(r, &p, px);
            (p, img)
        };
        paths.into_iter().map(with_img).collect()
    }

    pub fn refresh(&mut self) {
        self.theme = personalize::theme();
        self.settings = Settings::load();
        self.covered = covered();
    }

    /// Changes the settings, saves them and tells the dock.
    fn save(&mut self, change: impl FnOnce(&mut Settings)) -> crow_win32::Result<()> {
        self.settings = Settings::load();
        change(&mut self.settings);
        let r = self.settings.save();
        crate::tell_dock();
        r.map_err(crow_win32::Error::from)
    }

    fn reload_pictures(&mut self, r: &Renderer) {
        let px = crow_win32::dpi::to_px(TILE_W, crow_win32::dpi::system_dpi()) as u32;
        self.choices = Self::load_choices(r, &self.settings, self.current.as_deref(), px);
    }

    /// A folder was chosen ([`PICKED`]).
    pub fn picked(&mut self, r: &Renderer) {
        let new: Vec<String> = self.picked.1.try_iter().collect();
        let _ = self.save(|s| {
            for f in new {
                if !s
                    .wallpaper_folders
                    .iter()
                    .any(|o| o.eq_ignore_ascii_case(&f))
                {
                    s.wallpaper_folders.push(f);
                }
            }
        });
        self.reload_pictures(r);
    }

    /// Whether what is typed goes into the seconds box.
    pub fn typing(&self) -> bool {
        self.typed.is_some()
    }

    /// A typed character for the seconds box.
    pub fn type_char(&mut self, c: char) {
        match (c, &mut self.typed) {
            ('0'..='9', Some(t)) if t.len() < 6 => t.push(c),
            ('\u{8}', Some(t)) => {
                t.pop();
            }
            ('\r', _) => self.done_typing(),
            ('\u{1b}', t) => *t = None,
            _ => {}
        }
    }

    /// Keeps the seconds that were typed.
    pub fn done_typing(&mut self) {
        if let Some(n) = self.typed.take().and_then(|t| t.parse::<u32>().ok()) {
            let n = n.clamp(*WALLPAPER_SECONDS.start(), *WALLPAPER_SECONDS.end());
            let _ = self.save(|s| s.wallpaper_seconds = n);
        }
    }

    // Where the parts of the wallpaper section are, from the top down.

    fn wallpapers_y(area: Rect) -> f32 {
        Self::mode_row(area, 3).y
    }

    fn folders_card(&self, area: Rect) -> Rect {
        let n = self.settings.wallpaper_folders.len() as f32;
        let y = Self::wallpapers_y(area) + HEAD;
        Rect::new(area.x, y, area.w, ROW_H + n * FOLDER_H)
    }

    fn add_rect(card: Rect) -> Rect {
        Rect::new(card.right() - 14.0 - 124.0, card.y + 16.0, 124.0, 32.0)
    }

    fn folder_row(card: Rect, i: usize) -> Rect {
        let y = card.y + ROW_H - 4.0 + i as f32 * FOLDER_H;
        Rect::new(card.x + 8.0, y, card.w - 16.0, FOLDER_H - 4.0)
    }

    fn folder_x(row: Rect) -> Rect {
        Rect::new(row.right() - 36.0, row.y + 4.0, 28.0, 28.0)
    }

    fn rotate_card(&self, area: Rect) -> Rect {
        let f = self.folders_card(area);
        let more = if self.settings.wallpaper_rotate {
            OFTEN_H
        } else {
            0.0
        };
        Rect::new(area.x, f.bottom() + 6.0, area.w, ROW_H + more)
    }

    /// The choices of how often, then the box to type seconds into, then Shuffle.
    fn often_rects(&self, area: Rect) -> Vec<(Hit, Rect)> {
        if !self.settings.wallpaper_rotate {
            return Vec::new();
        }
        let card = self.rotate_card(area);
        let (y, gap) = (card.y + ROW_H, 6.0);
        let parts = OFTEN.len() as f32 + 3.0; // the box and Shuffle are one and a half each
        let w = (card.w - 36.0 - gap * (OFTEN.len() as f32 + 1.0)) / parts;
        let mut x = card.x + 18.0;
        let mut out = Vec::new();
        let hits = (0..OFTEN.len())
            .map(|i| (Hit::Often(i), w))
            .chain([(Hit::Seconds, 1.5 * w), (Hit::Shuffle, 1.5 * w)]);
        for (h, w) in hits {
            out.push((h, Rect::new(x, y, w, 34.0)));
            x += w + gap;
        }
        out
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

    fn grid_y(&self, area: Rect) -> f32 {
        self.rotate_card(area).bottom() + 6.0 + HEAD
    }

    fn tiles(&self, area: Rect) -> Vec<Rect> {
        let cols = ((area.w + GAP) / (TILE_W + GAP)).floor().max(1.0) as usize;
        let tw = (area.w - GAP * (cols - 1) as f32) / cols as f32;
        let th = tw * TILE_H / TILE_W;
        let y0 = self.grid_y(area);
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
            .map_or(self.grid_y(area), |r| r.bottom())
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
        let card = self.folders_card(area);
        if Self::add_rect(card).contains(x, y) {
            return Some(Hit::AddFolder);
        }
        let folders = 0..self.settings.wallpaper_folders.len();
        for i in folders {
            if Self::folder_x(Self::folder_row(card, i)).contains(x, y) {
                return Some(Hit::Folder(i));
            }
        }
        if let Some((h, _)) = self
            .often_rects(area)
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
        {
            return Some(h);
        }
        let top = Rect {
            h: ROW_H,
            ..self.rotate_card(area)
        };
        if top.contains(x, y) {
            return Some(Hit::Rotate);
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
    pub fn apply(&mut self, hit: Hit, r: &Renderer, win: Win) -> Option<(String, bool)> {
        if hit != Hit::Seconds {
            self.done_typing();
        }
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
            Hit::Folder(i) => {
                let res = self.save(|s| {
                    if i < s.wallpaper_folders.len() {
                        s.wallpaper_folders.remove(i);
                    }
                });
                self.reload_pictures(r);
                res
            }
            Hit::AddFolder => {
                let (tx, h) = (self.picked.0.clone(), win.hwnd());
                let spawned = std::thread::Builder::new().spawn(move || {
                    let _com = crow_win32::com::init_sta();
                    if let Some(f) = crow_win32::files::pick_folder("Wallpaper folder") {
                        let _ = tx.send(f);
                        h.post(PICKED, 0, 0);
                    }
                });
                spawned.map(|_| ()).map_err(crow_win32::Error::from)
            }
            Hit::Rotate => self.save(|s| s.wallpaper_rotate = !s.wallpaper_rotate),
            Hit::Shuffle => self.save(|s| s.wallpaper_shuffle = !s.wallpaper_shuffle),
            Hit::Often(i) => self.save(|s| s.wallpaper_seconds = OFTEN[i].1),
            Hit::Seconds => {
                self.typed = Some(String::new());
                Ok(())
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

        self.draw_wallpaper_rows(c, area, hover);

        // Wallpapers.
        let y = self.grid_y(area) - HEAD;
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
        c.text(&utf16("Windows’ themes"), &self.st.head, head, TEXT);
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

    fn draw_switch(c: &mut Canvas<'_>, sw: Rect, on: bool) {
        let off = Color::rgba(255, 255, 255, 0.16);
        c.fill_round_rect(sw, 11.0, if on { ACCENT } else { off });
        let x = if on { sw.right() - 11.0 } else { sw.x + 11.0 };
        c.fill_ellipse(x, sw.y + 11.0, 8.0, 8.0, TEXT);
    }

    /// The folders and the rotation.
    fn draw_wallpaper_rows(&self, c: &mut Canvas<'_>, area: Rect, hover: Option<Hit>) {
        let s = &self.settings;
        let lines = |c: &mut Canvas<'_>, r: Rect, title: &str, sub: &str, room: f32| {
            let w = r.w - 18.0 - room;
            let at = |y: f32, h: f32| Rect::new(r.x + 18.0, r.y + y, w, h);
            c.text(&utf16(title), &self.st.title, at(12.0, 22.0), TEXT);
            c.text(&utf16(sub), &self.st.sub, at(34.0, 18.0), MUTED);
        };
        let faint = Color::rgba(255, 255, 255, 0.06);
        let y = Self::wallpapers_y(area);
        c.text(
            &utf16("Wallpaper"),
            &self.st.head,
            Rect::new(area.x + 4.0, y, area.w, HEAD),
            TEXT,
        );

        let card = self.folders_card(area);
        c.fill_round_rect(card, 12.0, CARD);
        let sub = match (self.covered, s.wallpaper_folders.is_empty()) {
            (true, _) => "Wallpaper Engine is running and covers the wallpaper",
            (_, true) => "From Windows' own wallpapers, until you add a folder",
            _ => "From these folders and the folders in them",
        };
        lines(c, card, "Pictures", sub, 160.0);
        let add = Self::add_rect(card);
        let lit = hover == Some(Hit::AddFolder);
        c.fill_round_rect(add, 8.0, if lit { CARD_HOVER } else { faint });
        c.text(&utf16("Add a folder\u{2026}"), &self.st.button, add, TEXT);
        for (i, f) in s.wallpaper_folders.iter().enumerate() {
            let row = Self::folder_row(card, i);
            c.fill_round_rect(row, 8.0, faint);
            let icon = Rect::new(row.x + 8.0, row.y, 24.0, row.h);
            c.text(&[0xE8B7], &self.st.glyph, icon, MUTED);
            let name = Rect::new(row.x + 40.0, row.y, row.w - 84.0, row.h);
            let missing = !std::path::Path::new(f).is_dir();
            let shown = if missing {
                format!("{f}  (not there)")
            } else {
                f.clone()
            };
            c.text(&utf16(&shown), &self.st.sub, name, TEXT);
            let x = Self::folder_x(row);
            if hover == Some(Hit::Folder(i)) {
                c.fill_round_rect(x, 6.0, CARD_HOVER);
            }
            c.text(&[0xE711], &self.st.glyph, x, MUTED);
        }

        let card = self.rotate_card(area);
        c.fill_round_rect(card, 12.0, CARD);
        let top = Rect { h: ROW_H, ..card };
        let sub = match (s.wallpaper_rotate, s.wallpaper_shuffle) {
            (false, _) => "The picture stays until you change it".to_string(),
            (_, false) => format!("The next one every {}", often(s.wallpaper_seconds)),
            (_, true) => format!("Another one every {}", often(s.wallpaper_seconds)),
        };
        lines(c, top, "Change the picture automatically", &sub, 100.0);
        Self::draw_switch(c, Self::switch_rect(top), s.wallpaper_rotate);
        for (h, r) in self.often_rects(area) {
            let preset = OFTEN.iter().any(|o| o.1 == s.wallpaper_seconds);
            let (label, on) = match h {
                Hit::Often(i) => (
                    OFTEN[i].0.to_string(),
                    OFTEN[i].1 == s.wallpaper_seconds && self.typed.is_none(),
                ),
                Hit::Seconds => match &self.typed {
                    Some(t) => (format!("{t}| s"), true),
                    None if preset => ("Seconds\u{2026}".into(), false),
                    None => (format!("{} s", s.wallpaper_seconds), true),
                },
                _ => ("Shuffle".to_string(), s.wallpaper_shuffle),
            };
            let bg = if on {
                ACCENT
            } else if hover == Some(h) {
                CARD_HOVER
            } else {
                faint
            };
            c.fill_round_rect(r, 8.0, bg);
            let color = if on { TEXT } else { MUTED };
            c.text(&utf16(&label), &self.st.pill, r, color);
        }
    }
}

/// "45 seconds", "5 minutes", "2 hours".
fn often(seconds: u32) -> String {
    let (n, unit) = match seconds {
        s if s % 86_400 == 0 => (s / 86_400, "day"),
        s if s % 3600 == 0 => (s / 3600, "hour"),
        s if s % 60 == 0 => (s / 60, "minute"),
        s => (s, "second"),
    };
    if n == 1 {
        unit.to_string()
    } else {
        format!("{n} {unit}s")
    }
}

/// Wallpaper Engine runs.
fn covered() -> bool {
    crow_win32::Hwnd::find_by_class("WPEEventWindow").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_often() {
        assert_eq!(often(45), "45 seconds");
        assert_eq!(often(60), "minute");
        assert_eq!(often(5400), "90 minutes");
        assert_eq!(often(172_800), "2 days");
    }
}
