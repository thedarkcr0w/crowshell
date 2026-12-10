//! What is playing: the cover, the title, who it is by, and the buttons. Told by Windows'
//! media sessions when it changes; nothing is asked in between.

use std::sync::Arc;

use crow_render::{Canvas, Color, Image, Rect};
use crow_win32::media::{Media, NowPlaying};

use crate::gadget::{Cx, Gadget, Kit, Look, TOLD, Type, black, button, card, white};

const W: f32 = 292.0;
const H: f32 = 96.0;
const PAD: f32 = 12.0;
const COVER: f32 = H - 2.0 * PAD;

const CHANGED: u32 = TOLD;

const PREVIOUS: u32 = 1;
const PLAY: u32 = 2;
const NEXT: u32 = 3;

#[derive(Default)]
pub struct Playing {
    media: Option<Media>,
    now: Option<NowPlaying>,
    cover: Option<Image>,
}

impl Playing {
    pub fn new() -> Self {
        Self::default()
    }

    fn buttons() -> [(u32, Rect); 3] {
        [PREVIOUS, PLAY, NEXT].map(|id| {
            let x = PAD + COVER + 8.0 + (id - 1) as f32 * 36.0;
            (id, Rect::new(x, H - PAD - 29.0, 30.0, 30.0))
        })
    }
}

impl Gadget for Playing {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn has_settings(&self) -> bool {
        false
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        card(c, Rect::new(0.0, 0.0, W, H), 14.0);
        let cover = Rect::new(PAD, PAD, COVER, COVER);
        match &self.cover {
            Some(i) => c.fill_round_rect_image_cover(i, cover, 8.0),
            None => {
                let (a, b) = match self.now {
                    Some(_) => (
                        Color::rgba(124, 92, 220, 1.0),
                        Color::rgba(48, 120, 200, 1.0),
                    ),
                    None => (white(0.10), white(0.05)),
                };
                c.fill_round_rect_vgradient(cover, 8.0, a, b);
                let faint = white(if self.now.is_some() { 0.9 } else { 0.35 });
                kit.text(c, "\u{E8D6}", Type::glyph(26.0), cover, faint);
            }
        }
        c.stroke_round_rect(cover.inset(0.5, 0.5), 7.5, white(0.12), 1.0);
        let x = PAD + COVER + 12.0;
        let w = W - x - PAD;
        let Some(n) = &self.now else {
            let at = Rect::new(x, 0.0, w, H);
            kit.text(c, "Nothing is playing", Type::text(13.0), at, white(0.6));
            return;
        };
        let t = Type::display(14.5).semibold();
        kit.text(c, &n.title, t, Rect::new(x, 10.0, w, 22.0), white(0.97));
        let at = Rect::new(x, 31.0, w, 18.0);
        kit.text(c, &n.artist, Type::text(12.0), at, white(0.66));
        for (id, r) in Self::buttons() {
            let glyph = match id {
                PREVIOUS => '\u{E892}',
                PLAY if n.playing => '\u{E769}',
                PLAY => '\u{E768}',
                _ => '\u{E893}',
            };
            let hot = look.hot == Some(id);
            if id == PLAY && !hot {
                c.fill_round_rect(r, 15.0, white(0.10));
            }
            if hot {
                c.fill_round_rect(r, 15.0, black(0.10));
            }
            button(c, kit, r, glyph, 13.0, hot);
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.now.as_ref()?;
        Self::buttons()
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| id)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.media = Some(Media::start_with_covers(cx.win, CHANGED));
    }

    fn told(&mut self, cx: &mut Cx<'_>, _msg: u32) {
        let now = self.media.as_ref().and_then(Media::current);
        let bytes = |n: &Option<NowPlaying>| n.as_ref().and_then(|n| n.cover.clone());
        let (before, after) = (bytes(&self.now), bytes(&now));
        let same = match (&before, &after) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            _ => false,
        };
        if !same {
            let px = (COVER * cx.scale * 1.5).ceil() as u32;
            self.cover = after.and_then(|b| {
                let p = cx.kit.r.decode_bytes(&b, px).ok()?;
                cx.kit.r.image_from_pixels(&p, 96.0).ok()
            });
        }
        self.now = now;
        cx.redraw = true;
    }

    fn click(&mut self, _cx: &mut Cx<'_>, hit: Option<u32>) {
        let Some(m) = &self.media else { return };
        match hit {
            Some(PREVIOUS) => m.previous(),
            Some(PLAY) => m.toggle(),
            Some(NEXT) => m.next(),
            _ => {}
        }
    }

    fn show_sample(&mut self, _kit: &Kit) {
        self.now = Some(NowPlaying {
            title: "Murder of Crows".into(),
            artist: "The Night Flights".into(),
            playing: true,
            ..Default::default()
        });
    }
}
