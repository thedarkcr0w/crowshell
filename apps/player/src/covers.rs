//! The pictures of albums: read from the songs' files on a thread of their own, as far as
//! they are looked at. An album without one gets a picture made from its name.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use crow_render::{Align, Color, Image, Pixels, Rect, Renderer, TextStyle, WEIGHT_BOLD};
use crow_theme::FONT_DISPLAY;
use crow_ui::app::{READY, Ui};
use crow_win32::{Win, com, files};

/// Pixels of a picture: as large as they are shown on a display of 150 %.
const SIZE: u32 = 260;
/// More than these are not kept (a quarter of a megabyte each).
const MOST: usize = 120;

pub struct Covers {
    ask: Sender<PathBuf>,
    come: Receiver<(PathBuf, Option<Pixels>)>,
    /// `None`: asked for, or there is none. And when it was last drawn.
    known: HashMap<PathBuf, (Option<Image>, Instant)>,
    letter: TextStyle,
    live: bool,
}

impl Covers {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        Ok(Self {
            ask: channel().0,
            come: channel().1,
            known: HashMap::new(),
            letter: r.text_style(FONT_DISPLAY, 34.0, WEIGHT_BOLD, Align::Center)?,
            live: false,
        })
    }

    /// Starts reading pictures.
    pub fn start(&mut self, win: Win) {
        let (ask, asked) = channel::<PathBuf>();
        let (send, come) = channel();
        let spawned = std::thread::Builder::new()
            .name("covers".into())
            .spawn(move || {
                let _com = com::init_sta();
                while let Ok(path) = asked.recv() {
                    let b = files::picture_in(&path.to_string_lossy(), SIZE);
                    let pixels = b.map(|b| Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    });
                    if send.send((path, pixels)).is_err() {
                        return;
                    }
                    win.post(READY, 0, 0);
                }
            });
        self.live = spawned.is_ok();
        (self.ask, self.come) = (ask, come);
    }

    /// Takes in what was read; whether there was something.
    pub fn take(&mut self, r: &Renderer) -> bool {
        let mut any = false;
        while let Ok((path, pixels)) = self.come.try_recv() {
            let image = pixels.and_then(|p| r.image_from_pixels(&p, 96.0).ok());
            self.known.insert(path, (image, Instant::now()));
            any = true;
        }
        any
    }

    /// Lets go of what the pictures are drawn with.
    pub fn release(&self) {
        let images = self.known.values().filter_map(|k| k.0.as_ref());
        images.for_each(Image::release);
    }

    /// Draws the picture of a song's album into a square.
    pub fn draw(&mut self, ui: &mut Ui<'_, '_>, song: &Path, name: &str, r: Rect, radius: f32) {
        if self.live && !self.known.contains_key(song) {
            if self.known.len() >= MOST {
                // The half that was drawn last stays.
                let mut drawn: Vec<Instant> = self.known.values().map(|k| k.1).collect();
                drawn.sort_unstable();
                let middle = drawn[drawn.len() / 2];
                self.known.retain(|_, k| k.1 >= middle);
            }
            self.known
                .insert(song.to_path_buf(), (None, Instant::now()));
            let _ = self.ask.send(song.to_path_buf());
        }
        if let Some((img, drawn)) = self.known.get_mut(song) {
            *drawn = Instant::now();
            if let Some(img) = img {
                ui.c.fill_round_rect_image_cover(img, r, radius);
                return;
            }
        }
        // Colors of its own, always the same ones.
        let h = name
            .bytes()
            .fold(17u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
        let hue = |off: f32, light: f32| {
            let h = (h % 360) as f32 / 60.0 + off;
            let f = |n: f32| {
                let k = (n + h) % 6.0;
                let v = light - light * 0.62 * k.min(4.0 - k).clamp(0.0, 1.0);
                (v * 255.0) as u8
            };
            Color::rgba(f(5.0), f(3.0), f(1.0), 1.0)
        };
        ui.c.fill_round_rect_vgradient(r, radius, hue(0.0, 0.62), hue(0.9, 0.30));
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let white = |a| Color::rgba(255, 255, 255, a);
        ui.c.stroke_ellipse(cx, cy, r.w * 0.36, r.w * 0.36, white(0.10), r.w * 0.05);
        ui.c.stroke_ellipse(cx, cy, r.w * 0.24, r.w * 0.24, white(0.07), r.w * 0.03);
        if r.w > 90.0 {
            let mut words = name.split_whitespace().filter_map(|w| w.chars().next());
            let two: String = words.by_ref().take(2).collect();
            ui.text(&two.to_uppercase(), &self.letter, r, white(0.85));
        } else {
            let g = Rect::new(r.x, r.y, r.w, r.h);
            let st = ui.st;
            ui.glyph('\u{E8D6}', &st.glyph, g, white(0.8));
        }
    }
}
