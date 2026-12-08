//! Settings > Default apps: which app opens web links, mail, PDFs, pictures, video, music,
//! text and archives, with its icon, and "Change" for each, which opens Windows' own chooser
//! ("How do you want to open"). Windows lets users, not programs, set defaults, so CrowShell
//! only shows them and opens that chooser; it never writes an association.
//!
//! The chooser is modal, so it runs on a thread of its own and posts [`READY`] when it
//! closes, and the list is read again.

use std::collections::HashMap;

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::Win;

/// Posted when the chooser closed.
pub const READY: u32 = crow_win32::msg::WM_APP + 32;

const ROW_H: f32 = 60.0;
const GAP: f32 = 6.0;
const ICON: f32 = 28.0;

/// (association, what it is, glyph when no icon).
const TYPES: [(&str, &str, char); 11] = [
    ("http", "Web browser (links)", '\u{E774}'),
    ("mailto", "Email (mail links)", '\u{E715}'),
    (".pdf", "PDF documents", '\u{EA90}'),
    (".jpg", "Photos (JPEG)", '\u{EB9F}'),
    (".png", "Pictures (PNG)", '\u{EB9F}'),
    (".mp4", "Videos (MP4)", '\u{E714}'),
    (".mkv", "Videos (MKV)", '\u{E714}'),
    (".mp3", "Music (MP3)", '\u{EC4F}'),
    (".txt", "Text files", '\u{E8A5}'),
    (".zip", "ZIP archives", '\u{E7B8}'),
    (".html", "Web pages (files)", '\u{E774}'),
];

pub const LINKS: [(&str, &str); 2] = [
    ("Choose defaults by app", "ms-settings:defaultapps"),
    ("Defaults by file type", "ms-settings:defaultapps"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Change(usize),
    Link(usize),
}

struct Styles {
    title: TextStyle,
    sub: TextStyle,
    app: TextStyle,
    glyph: TextStyle,
    button: TextStyle,
}

pub struct DefaultsPage {
    /// Per type: (app name, its program), or `None` when nothing is set.
    apps: Vec<Option<(String, Option<String>)>>,
    win: Option<Win>,
    st: Styles,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl DefaultsPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let mut p = Self {
            apps: Vec::new(),
            win,
            st: Styles {
                title: r.text_style(FONT, 13.0, S, Align::Leading)?,
                sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
                app: r.text_style(FONT, 12.5, N, Align::Leading)?,
                glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
            },
        };
        p.refresh();
        Ok(p)
    }

    /// Reads the defaults (registry reads; fast).
    pub fn refresh(&mut self) {
        self.apps = TYPES
            .iter()
            .map(|(a, ..)| crow_win32::defaults::default_app(a))
            .collect();
    }

    /// Programs whose icons the page shows.
    pub fn icon_paths(&self) -> Vec<String> {
        self.apps
            .iter()
            .filter_map(|a| a.as_ref().and_then(|(_, exe)| exe.clone()))
            .collect()
    }

    fn rows(area: Rect) -> Vec<Rect> {
        (0..TYPES.len())
            .map(|i| Rect::new(area.x, area.y + i as f32 * (ROW_H + GAP), area.w, ROW_H))
            .collect()
    }

    fn button(row: Rect) -> Rect {
        Rect::new(
            row.right() - 14.0 - 96.0,
            row.y + (ROW_H - 32.0) / 2.0,
            96.0,
            32.0,
        )
    }

    fn link_rects(area: Rect) -> Vec<Rect> {
        let y = area.y + TYPES.len() as f32 * (ROW_H + GAP) + 10.0;
        let w = (area.w - 8.0) / 2.0;
        (0..LINKS.len())
            .map(|i| Rect::new(area.x + i as f32 * (w + 8.0), y, w, 40.0))
            .collect()
    }

    pub fn content_height(&self, area: Rect) -> f32 {
        Self::link_rects(area)[0].bottom() + 16.0 - area.y
    }

    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        if let Some(i) = Self::rows(area)
            .iter()
            .position(|r| Self::button(*r).contains(x, y))
        {
            return Some(Hit::Change(i));
        }
        Self::link_rects(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(Hit::Link)
    }

    /// Applies a click; returns a message to show, if any.
    pub fn apply(&mut self, hit: Hit) -> Option<(String, bool)> {
        match hit {
            Hit::Link(i) => crow_win32::shell::open(LINKS[i].1)
                .err()
                .map(|e| (format!("Can't open it: {}", e.message()), true)),
            Hit::Change(i) => {
                let win = self.win?;
                let assoc = TYPES[i].0;
                let owner = win.hwnd();
                let _ = std::thread::Builder::new()
                    .name("settings-open-with".into())
                    .spawn(move || {
                        let _com = crow_win32::com::init_sta();
                        if let Err(e) = crow_win32::defaults::choose(Some(owner), assoc) {
                            eprintln!("open with {assoc}: {e}");
                        }
                        win.post(READY, 0, 0);
                    });
                None
            }
        }
    }

    pub fn draw(
        &self,
        c: &mut Canvas<'_>,
        area: Rect,
        hover: Option<Hit>,
        icons: &HashMap<String, Option<Image>>,
    ) {
        for (i, (r, (assoc, title, glyph))) in Self::rows(area).iter().zip(TYPES).enumerate() {
            c.fill_round_rect(*r, 12.0, CARD);
            let b = Self::button(*r);
            let tx = r.x + 18.0;
            let col = r.x + r.w * 0.42;
            c.text(
                &utf16(title),
                &self.st.title,
                Rect::new(tx, r.y + 10.0, col - tx - 10.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(assoc),
                &self.st.sub,
                Rect::new(tx, r.y + 32.0, col - tx - 10.0, 18.0),
                MUTED,
            );
            let ir = Rect::new(col, r.y + (ROW_H - ICON) / 2.0, ICON, ICON);
            match self.apps.get(i).and_then(|a| a.as_ref()) {
                Some((name, exe)) => {
                    let icon = exe
                        .as_ref()
                        .and_then(|e| icons.get(&e.to_lowercase()))
                        .and_then(|o| o.as_ref());
                    match icon {
                        Some(img) => c.image(img, ir, 1.0),
                        None => {
                            c.fill_round_rect(ir, 8.0, Color::rgba(10, 132, 255, 0.18));
                            c.text(&utf16(&glyph.to_string()), &self.st.glyph, ir, ACCENT);
                        }
                    }
                    c.text(
                        &utf16(name),
                        &self.st.app,
                        Rect::new(ir.right() + 10.0, r.y, b.x - ir.right() - 20.0, ROW_H),
                        TEXT,
                    );
                }
                None => {
                    c.text(
                        &utf16("No app set"),
                        &self.st.app,
                        Rect::new(col, r.y, b.x - col - 10.0, ROW_H),
                        FAINT,
                    );
                }
            }
            let bg = if hover == Some(Hit::Change(i)) {
                CARD_HOVER
            } else {
                Color::rgba(255, 255, 255, 0.08)
            };
            c.fill_round_rect(b, 8.0, bg);
            c.text(&utf16("Change"), &self.st.button, b, TEXT);
        }
        for (i, r) in Self::link_rects(area).iter().enumerate() {
            c.fill_round_rect(
                *r,
                10.0,
                if hover == Some(Hit::Link(i)) {
                    CARD_HOVER
                } else {
                    CARD
                },
            );
            c.text(&utf16(LINKS[i].0), &self.st.button, *r, TEXT);
        }
    }
}
