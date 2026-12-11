//! Pages that begin with pictures to choose from (screen savers, themes, mouse pointers) and
//! go on with rows: a [`Tiled`] source says what the pictures are, [`TiledPage`] shows them
//! above the source's [`ListPage`].

use std::collections::HashMap;
use std::path::PathBuf;

use crow_render::{Align, Canvas, Color, Image, Pixels, Rect, Renderer, TextStyle};
use crow_theme::window::CARD;
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_win32::{Win, dpi};

use crate::page::{ListPage, Note, Page, Source, Stop};

/// Tile `i` was clicked: `TILE + i`. The ids of rows are below.
pub const TILE: usize = 1_000_000;

#[derive(Clone, Default)]
pub struct Tile {
    pub label: String,
    /// The picture's file; until it is there, and without one, the glyph.
    pub picture: Option<PathBuf>,
    pub glyph: char,
    /// The one in use.
    pub on: bool,
    /// Its background, where the picture does not cover all of it.
    pub back: Option<Color>,
}

/// What a [`TiledPage`] shows.
pub trait Tiled: Source {
    fn tiles(&mut self) -> Vec<Tile>;
    /// Tile `i` was clicked.
    fn chosen(&mut self, i: usize, win: Win) -> Note;
    /// Width by height of the pictures.
    fn shape(&self) -> f32 {
        16.0 / 9.0
    }
    /// Pictures are drawn whole, in the middle of their tiles.
    fn whole(&self) -> bool {
        false
    }
    /// Draws what is not in a file over tile `i`'s picture.
    fn over(&self, _i: usize, _c: &mut Canvas<'_>, _r: Rect) {}
}

const GAP: f32 = 12.0;
const LABEL_H: f32 = 30.0;
const LEAST_W: f32 = 180.0;

pub struct TiledPage<S> {
    list: ListPage<S>,
    tiles: Vec<Tile>,
    /// Pictures that were read, and when their files were written.
    pictures: HashMap<PathBuf, (std::time::SystemTime, Image)>,
    renderer: Renderer,
    label: TextStyle,
    glyph: TextStyle,
}

impl<S: Tiled> TiledPage<S> {
    pub fn new(r: &Renderer, source: S) -> crow_render::Result<Self> {
        let mut p = Self {
            list: ListPage::new(r, source)?,
            tiles: Vec::new(),
            pictures: HashMap::new(),
            renderer: r.clone(),
            label: r.text_style(FONT, 12.0, crow_render::WEIGHT_NORMAL, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 30.0, crow_render::WEIGHT_NORMAL, Align::Center)?,
        };
        p.look();
        Ok(p)
    }

    /// Reads the tiles again, and their pictures where they are new.
    fn look(&mut self) {
        self.tiles = self.list.source.tiles();
        let width = dpi::to_px(LEAST_W * 1.4, dpi::system_dpi()) as u32;
        let files: Vec<PathBuf> = self
            .tiles
            .iter()
            .filter_map(|t| t.picture.clone())
            .collect();
        self.pictures.retain(|f, _| files.contains(f));
        for f in files {
            let Some(written) = f.metadata().ok().and_then(|m| m.modified().ok()) else {
                continue;
            };
            if self.pictures.get(&f).is_some_and(|(w, _)| *w == written) {
                continue;
            }
            let max = (width, width);
            if let Ok(p) = self.renderer.decode_photo(&f.to_string_lossy(), max, 0) {
                let pixels: &Pixels = &p.pixels;
                if let Ok(i) = self.renderer.image_from_pixels(pixels, 96.0) {
                    self.pictures.insert(f, (written, i));
                }
            }
        }
    }

    fn rects(&self, area: Rect) -> Vec<Rect> {
        let cols = ((area.w + GAP) / (LEAST_W + GAP)).floor().max(1.0);
        let w = (area.w - GAP * (cols - 1.0)) / cols;
        let h = (w / self.list.source.shape()).round() + LABEL_H;
        (0..self.tiles.len())
            .map(|i| {
                let (row, col) = ((i / cols as usize) as f32, (i % cols as usize) as f32);
                Rect::new(area.x + col * (w + GAP), area.y + row * (h + GAP), w, h)
            })
            .collect()
    }

    /// Where the rows begin.
    fn below(&self, area: Rect) -> Rect {
        let y = self
            .rects(area)
            .last()
            .map_or(area.y, |r| r.bottom() + 18.0);
        Rect::new(area.x, y, area.w, area.h)
    }
}

impl<S: Tiled> Page for TiledPage<S> {
    fn place(&self, area: Rect, title: &str) -> Option<Rect> {
        self.list.place(self.below(area), title)
    }

    fn refresh(&mut self) {
        self.list.refresh();
        self.look();
    }

    fn woke(&mut self) -> Note {
        let note = self.list.woke();
        self.look();
        note
    }

    fn busy(&self) -> bool {
        self.list.busy()
    }

    fn settle(&mut self) {
        let _ = self.list.woke();
        self.look();
    }

    fn height(&self, area: Rect) -> f32 {
        let below = self.below(area);
        below.y - area.y + self.list.height(below)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        self.rects(area)
            .iter()
            .position(|r| r.contains(x, y))
            .map(|i| TILE + i)
            .or_else(|| self.list.hit(self.below(area), x, y))
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let tiles = self.rects(area).into_iter().enumerate();
        let mut v: Vec<Stop> = tiles.map(|(i, r)| (TILE + i, r)).collect();
        v.extend(self.list.stops(self.below(area)));
        v
    }

    fn typing(&self) -> Option<usize> {
        self.list.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.list.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let note = match hit.checked_sub(TILE) {
            Some(i) => self.list.source.chosen(i, win),
            None => self.list.click(hit, win),
        };
        self.list.reload();
        self.look();
        note
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let note = self.list.typed(c)?;
        self.look();
        Some(note)
    }

    fn pasted(&mut self, text: &str) {
        self.list.pasted(text);
    }

    fn minimized(&self) {
        self.list.minimized();
        self.pictures.values().for_each(|(_, i)| i.release());
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        for (i, (t, at)) in self.tiles.iter().zip(self.rects(area)).enumerate() {
            if at.bottom() < view.y || at.y > view.bottom() {
                continue;
            }
            let pic = Rect::new(at.x, at.y, at.w, at.h - LABEL_H);
            c.fill_round_rect(pic, 12.0, t.back.unwrap_or(CARD));
            let image = t.picture.as_ref().and_then(|f| self.pictures.get(f));
            match image {
                Some((_, img)) if self.list.source.whole() => {
                    crow_ui::kit::fit(c, img, pic.inset(10.0, 10.0));
                }
                Some((_, img)) => c.fill_round_rect_image_cover(img, pic, 12.0),
                None if t.glyph != '\0' => {
                    let g: Vec<u16> = t.glyph.to_string().encode_utf16().collect();
                    c.text(&g, &self.glyph, pic, FAINT);
                }
                None => {}
            }
            self.list.source.over(i, c, pic);
            let hot = hover == Some(TILE + i);
            if t.on {
                c.stroke_round_rect(pic.inset(1.5, 1.5), 10.5, ACCENT, 3.0);
            } else if hot {
                c.stroke_round_rect(pic.inset(1.0, 1.0), 11.0, TEXT.with_alpha(0.7), 2.0);
            }
            let label = Rect::new(at.x, pic.bottom(), at.w, LABEL_H);
            let text: Vec<u16> = t.label.encode_utf16().collect();
            let color = if t.on || hot { TEXT } else { MUTED };
            c.text(&text, &self.label, label, color);
        }
        // Rows over tiles are never seen, but their hover is not a tile's.
        let rows = hover.filter(|h| *h < TILE);
        self.list.draw(c, r, self.below(area), view, rows);
    }
}

/// Where pictures that were drawn for tiles are kept.
pub fn cache() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("pictures"))
}
