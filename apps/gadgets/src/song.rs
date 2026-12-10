//! What is playing, in four designs: the cover with words and buttons, a record that turns, a
//! long bar, and the cover alone. Windows' media sessions tell when it changes.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_render::{Canvas, Color, Image, Paint, Pixels, Rect};
use crow_theme::FONT_DISPLAY;
use crow_win32::Win;
use crow_win32::media::{Media, NowPlaying};

use crate::gadget::{Cx, Gadget, Kit, Look, Seen, TOLD, Type, black, button, white};
use crate::moving::{Brush, Moving, Spot};
use crate::options::Control;
use crate::store::Opts;
use crate::style::{self, Back, Ink, PAD, Shade, Sheet, Tone, face, look_controls};

const CHANGED: u32 = TOLD;
/// The record began to turn, or stands still.
const TURNS: u32 = TOLD + 1;
const T_LOOK: usize = 1;

const PREVIOUS: u32 = 1;
const PLAY: u32 = 2;
const NEXT: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Design {
    Card,
    Vinyl,
    Wide,
    Cover,
}

impl Design {
    fn read(opts: &Opts) -> Self {
        match opts.get("design") {
            Some("vinyl") => Design::Vinyl,
            Some("wide") => Design::Wide,
            Some("cover") => Design::Cover,
            _ => Design::Card,
        }
    }

    fn size(self) -> (f32, f32) {
        match self {
            Design::Card => (360.0, 112.0),
            Design::Vinyl => (420.0, 196.0),
            Design::Wide => (600.0, 60.0),
            Design::Cover => (240.0, 240.0),
        }
    }
}

/// A cover to look at, where there is no music.
pub fn sample_cover(kit: &Kit) -> Option<Image> {
    let p = kit.r.pixels(400, 400, 96, |c| {
        let all = Rect::new(0.0, 0.0, 400.0, 400.0);
        let rgb = |r, g, b| Color::rgba(r, g, b, 1.0);
        c.fill_round_rect_vgradient(all, 0.0, rgb(36, 22, 74), rgb(242, 106, 92));
        c.fill_circle_radial(
            (270.0, 170.0),
            240.0,
            Color::rgba(255, 214, 140, 0.75),
            Color::rgba(255, 160, 120, 0.0),
        );
        c.fill_ellipse(262.0, 176.0, 74.0, 74.0, rgb(255, 232, 186));
        for (y, color) in [
            (250.0, rgb(142, 58, 108)),
            (300.0, rgb(84, 36, 88)),
            (350.0, rgb(38, 18, 56)),
        ] {
            let mut v = vec![(0.0, 400.0)];
            for i in 0..=40 {
                let x = i as f32 * 10.0;
                let k = ((x + y * 3.0) / 92.0).sin() * 24.0 + ((x + y) / 37.0).sin() * 9.0;
                v.push((x, y + k));
            }
            v.push((400.0, 400.0));
            c.fill_polygon(&v, color);
        }
    });
    kit.r.image_from_pixels(&p.ok()?, 96.0).ok()
}

/// A record: the disk, and the cover as its label. `turns` is how far around it is.
fn draw_record(c: &mut Canvas<'_>, mid: (f32, f32), r: f32, cover: Option<&Image>, turns: f32) {
    let dark = |v: u8, a: f32| Color::rgba(v, v, v.saturating_add(2), a);
    let disk = Rect::new(mid.0 - r, mid.1 - r, 2.0 * r, 2.0 * r);
    style::shadow(c, disk, r, 22.0, 0.55);
    c.fill_round_rect_vgradient(disk, r, dark(30, 1.0), dark(12, 1.0));
    c.stroke_ellipse(mid.0, mid.1, r - 0.75, r - 0.75, white(0.12), 1.5);
    let mut k = r * 0.46;
    let mut i = 0;
    while k < r - 4.0 {
        // Between songs there is a gap.
        let a = if i % 9 == 8 { 0.0 } else { 0.065 };
        c.stroke_ellipse(mid.0, mid.1, k, k, white(a), 0.8);
        k += 2.3;
        i += 1;
    }
    // Light on the grooves; it stays where it is.
    for side in [0.125, 0.625] {
        for (w, a) in [(0.060, 0.030), (0.036, 0.040), (0.016, 0.050)] {
            let point = |t: f32, r: f32| {
                let a = t * core::f32::consts::TAU;
                (mid.0 + a.sin() * r, mid.1 - a.cos() * r)
            };
            let mut v = vec![point(side, r * 0.42)];
            v.extend((0..=8).map(|i| point(side - w + w * i as f32 / 4.0, r - 3.0)));
            c.fill_polygon(&v, white(a));
        }
    }
    let l = r * 0.42;
    let label = Rect::new(mid.0 - l, mid.1 - l, 2.0 * l, 2.0 * l);
    c.turned(mid, turns, |c| match cover {
        Some(i) => c.fill_round_rect_image_cover(i, label, l),
        None => {
            let (a, b) = (Color::rgba(224, 92, 72, 1.0), Color::rgba(160, 48, 64, 1.0));
            c.fill_round_rect_vgradient(label, l, a, b);
            c.fill_rect(
                Rect::new(mid.0 - l * 0.6, mid.1 + l * 0.45, l * 1.2, 2.0),
                white(0.5),
            );
        }
    });
    c.stroke_ellipse(mid.0, mid.1, l, l, black(0.35), 1.5);
    c.fill_ellipse(mid.0, mid.1, 5.0, 5.0, dark(16, 1.0));
    c.fill_ellipse(mid.0, mid.1, 2.6, 2.6, Color::rgba(176, 178, 184, 1.0));
}

/// What the record and its thread share.
struct Turning {
    plays: AtomicBool,
    changed: AtomicBool,
    /// The thread draws it; else the gadget's own window does.
    turns: AtomicBool,
    /// How far around it is, as the bits of an `f32`.
    angle: AtomicU32,
    shown: Mutex<(Spot, Option<Arc<Pixels>>)>,
}

fn turn(picture: Win, owner: Win, t: &Turning, end: &AtomicBool) -> crow_win32::Result<()> {
    /// A turn takes as long as a record's at 33 1/3.
    const TURN: f32 = 1.8;
    const FPS: f32 = 30.0;
    let mut brush = Brush::default();
    let mut cover: Option<(Arc<Pixels>, Image)> = None;
    let mut turns = 0.0f32;
    let mut speed = 0.0f32;
    let mut last = Instant::now();
    while !end.load(SeqCst) {
        let plays = t.plays.load(SeqCst);
        let changed = t.changed.swap(false, SeqCst);
        if !plays && speed <= 0.0 && !(changed && brush.is_made()) {
            if t.turns.swap(false, SeqCst) {
                // The gadget's window draws it as it is; then the graphics card can go.
                t.angle.store(turns.to_bits(), SeqCst);
                owner.post(TURNS, 0, 0);
                std::thread::park_timeout(Duration::from_millis(400));
                continue;
            }
            brush.drop();
            std::thread::park();
            last = Instant::now();
            continue;
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.1);
        last = now;
        speed = (speed + if plays { dt } else { -dt } * 1.6).clamp(0.0, 1.0);
        turns = (turns + speed * dt / TURN).fract();
        let (spot, wanted) = match t.shown.lock() {
            Ok(s) => s.clone(),
            Err(_) => return Ok(()),
        };
        let same = match (&wanted, &cover) {
            (Some(a), Some((b, _))) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let kit = Kit::new()?;
            cover = wanted.and_then(|p| {
                let i = kit.r.image_from_pixels(&p, 96.0).ok()?;
                Some((p, i))
            });
        }
        brush.show(picture, spot, |c, _| {
            let i = cover.as_ref().map(|c| &c.1);
            draw_record(c, RECORD.0, RECORD.1, i, turns);
        })?;
        if !t.turns.swap(true, SeqCst) {
            owner.post(TURNS, 0, 0);
        }
        let next = now + Duration::from_secs_f32(1.0 / FPS);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    Ok(())
}

/// Where the record is: its middle, and its size.
const RECORD: ((f32, f32), f32) = ((98.0, 98.0), 94.0);

pub struct Song {
    design: Design,
    ink: Ink,
    opts: Opts,
    media: Option<Media>,
    now: Option<NowPlaying>,
    cover: Option<Image>,
    turning: Option<(Arc<Turning>, Moving)>,
}

impl Song {
    pub fn new(_kit: &Kit, opts: &Opts) -> Self {
        Self {
            design: Design::read(opts),
            ink: Ink::read(opts, ("white", "accent", Shade::Soft)),
            opts: opts.clone(),
            media: None,
            now: None,
            cover: None,
            turning: None,
        }
    }

    /// What room there is around it, for what is behind it.
    fn pad(&self) -> f32 {
        match (self.ink.back, self.design) {
            (Back::None, _) | (_, Design::Cover) => 0.0,
            _ => PAD,
        }
    }

    fn buttons(&self) -> [(u32, Rect); 3] {
        let p = self.pad();
        let (w, h) = self.design.size();
        let (x, y, step, d) = match self.design {
            Design::Card => (126.0, 76.0, 40.0, 34.0),
            Design::Vinyl => (214.0, 126.0, 46.0, 38.0),
            Design::Wide => (w - 132.0, (h - 36.0) / 2.0, 44.0, 36.0),
            Design::Cover => (w / 2.0 - 70.0, h - 56.0, 48.0, 44.0),
        };
        [PREVIOUS, PLAY, NEXT].map(|id| {
            let x = p + x + (id - 1) as f32 * step;
            (id, Rect::new(x, p + y, d, d))
        })
    }

    fn draw_cover(&self, c: &mut Canvas<'_>, kit: &Kit, r: Rect, radius: f32) {
        style::shadow(c, r, radius, 22.0, 0.5);
        match &self.cover {
            Some(i) => c.fill_round_rect_image_cover(i, r, radius),
            None => {
                let (a, b) = (Color::rgba(74, 66, 110, 1.0), Color::rgba(34, 40, 64, 1.0));
                c.fill_round_rect_vgradient(r, radius, a, b);
                let t = Type::glyph(r.h * 0.32);
                kit.text(c, "\u{E8D6}", t, r, white(0.8));
            }
        }
        c.stroke_round_rect(r.inset(0.5, 0.5), radius - 0.5, white(0.12), 1.0);
    }

    fn draw_buttons(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let Some(n) = &self.now else { return };
        for (id, r) in self.buttons() {
            let glyph = match id {
                PREVIOUS => '\u{E892}',
                PLAY if n.playing => '\u{E769}',
                PLAY => '\u{E768}',
                _ => '\u{E893}',
            };
            let hot = look.hot == Some(id);
            let size = if id == PLAY { 17.0 } else { 14.0 };
            match self.ink.back {
                Back::Light => {
                    if hot {
                        c.fill_round_rect(r, r.h / 2.0, black(0.08));
                    }
                    kit.text(c, &glyph.to_string(), Type::glyph(size), r, self.ink.color);
                }
                Back::None => {
                    // On a wallpaper: a dark seat, so that it can be seen on any.
                    c.fill_round_rect(r, r.h / 2.0, black(if hot { 0.6 } else { 0.34 }));
                    button(c, kit, r, glyph, size, false);
                }
                _ => button(c, kit, r, glyph, size, hot),
            }
        }
    }

    /// The title and the artist, and where they go.
    fn words(
        &self,
        kit: &Kit,
        x: f32,
        (y1, y2): (f32, f32),
        room: f32,
        sizes: (f32, f32),
    ) -> Sheet {
        let mut s = Sheet::new(x + room, y2 + 10.0);
        let (title, artist) = match &self.now {
            Some(n) => (n.title.as_str(), n.artist.as_str()),
            None => ("Nothing is playing", ""),
        };
        let big = face(&self.opts, FONT_DISPLAY, sizes.0, 600);
        let small = face(&self.opts, FONT_DISPLAY, sizes.1, 400);
        let lead = crow_render::Align::Leading;
        for (t, f, y, a) in [(title, &big, y1, 1.0), (artist, &small, y2, 0.85)] {
            if let Some(l) = style::fitted(kit, t, f, room) {
                s.line(l, (x, y), lead, Tone::Main(a));
            }
        }
        s
    }

    /// Words over what is there already: only their shadow and themselves.
    fn ink_only(&self) -> Ink {
        Ink {
            back: Back::None,
            ..self.ink
        }
    }

    fn tell_record(&self, cover: Option<Option<Arc<Pixels>>>, seen: bool) {
        let Some((t, moving)) = &self.turning else {
            return;
        };
        if let Some(c) = cover
            && let Ok(mut s) = t.shown.lock()
        {
            s.1 = c;
        }
        let plays = seen && self.now.as_ref().is_some_and(|n| n.playing);
        t.plays.store(plays, SeqCst);
        t.changed.store(true, SeqCst);
        moving.wake();
    }

    /// The record stops while nobody sees it.
    fn look(&mut self, cx: &mut Cx<'_>) {
        if self.turning.is_none() {
            return;
        }
        let plays = self.now.as_ref().is_some_and(|n| n.playing);
        let seen = cx.seen();
        cx.set_paused(plays && seen == Seen::Covered);
        self.tell_record(None, seen == Seen::Yes);
        match seen {
            Seen::Yes if plays => cx.win.set_timer(T_LOOK, 1500),
            Seen::Covered if plays => cx.win.set_timer(T_LOOK, 10_000),
            _ => cx.win.kill_timer(T_LOOK),
        }
    }

    fn begin(&mut self, cx: &mut Cx<'_>) {
        self.turning = None;
        if self.design != Design::Vinyl {
            return;
        }
        let t = Arc::new(Turning {
            plays: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            turns: AtomicBool::new(false),
            angle: AtomicU32::new(0.03f32.to_bits()),
            shown: Mutex::new((Spot::default(), None)),
        });
        let (its, owner) = (t.clone(), cx.win);
        match Moving::start(cx.win, move |w, end| turn(w, owner, &its, end)) {
            Ok(m) => self.turning = Some((t, m)),
            Err(e) => eprintln!("record: {e}"),
        }
    }
}

impl Gadget for Song {
    fn size(&self) -> (f32, f32) {
        let (w, h) = self.design.size();
        let p = self.pad();
        (w + 2.0 * p, h + 2.0 * p)
    }

    fn solid(&self) -> bool {
        true
    }

    fn ink(&mut self) -> Option<&mut Ink> {
        (self.design != Design::Cover).then_some(&mut self.ink)
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size();
        let p = self.pad();
        if self.design != Design::Cover {
            style::draw_back(c, Rect::new(0.0, 0.0, w, h), self.ink.back);
        }
        let ink = self.ink_only();
        match self.design {
            Design::Card => {
                let s = 108.0;
                self.draw_cover(c, kit, Rect::new(p, p + 2.0, s, s), 12.0);
                let x = p + s + 20.0;
                let room = w - p - x;
                self.words(kit, x, (p + 28.0, p + 54.0), room, (21.0, 15.0))
                    .draw(c, &ink);
                self.draw_buttons(c, kit, look);
            }
            Design::Vinyl => {
                let mut own = Some(0.03);
                if let Some((t, _)) = &self.turning {
                    let (x, y) = c.origin();
                    if let Ok(mut s) = t.shown.lock() {
                        s.0 = Spot {
                            origin: (x + p, y + p),
                            dpi: c.dpi(),
                        };
                    }
                    let turns = t.turns.load(SeqCst);
                    own = (!turns).then(|| f32::from_bits(t.angle.load(SeqCst)));
                }
                if let Some(a) = own {
                    c.moved((p, p), |c| {
                        draw_record(c, RECORD.0, RECORD.1, self.cover.as_ref(), a);
                    });
                }
                let x = p + 214.0;
                self.words(kit, x, (p + 74.0, p + 104.0), w - p - x, (24.0, 16.0))
                    .draw(c, &ink);
                self.draw_buttons(c, kit, look);
            }
            Design::Wide => {
                self.draw_cover(c, kit, Rect::new(p, p, h - 2.0 * p, h - 2.0 * p), 10.0);
                let x = p + 78.0;
                let room = w - 2.0 * p - 78.0 - 144.0;
                self.words(kit, x, (p + 26.0, p + 49.0), room, (19.0, 14.0))
                    .draw(c, &ink);
                self.draw_buttons(c, kit, look);
            }
            Design::Cover => {
                let r = Rect::new(0.0, 0.0, w, h);
                self.draw_cover(c, kit, r, 16.0);
                if look.over && self.now.is_some() {
                    let low = Rect::new(0.0, h * 0.36, w, h * 0.64);
                    c.clip(low, |c| {
                        let fade = Paint::down(low, black(0.0), black(0.82));
                        c.fill_round_rects_paint(&[r], 16.0, &fade);
                    });
                    self.words(kit, 18.0, (h - 88.0, h - 67.0), w - 36.0, (18.0, 13.5))
                        .draw(c, &ink);
                    for (id, r) in self.buttons() {
                        let glyph = match (id, self.now.as_ref().is_some_and(|n| n.playing)) {
                            (PREVIOUS, _) => '\u{E892}',
                            (PLAY, true) => '\u{E769}',
                            (PLAY, false) => '\u{E768}',
                            _ => '\u{E893}',
                        };
                        let size = if id == PLAY { 20.0 } else { 15.0 };
                        button(c, kit, r, glyph, size, look.hot == Some(id));
                    }
                }
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.now.as_ref()?;
        self.buttons()
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| id)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.begin(cx);
        self.media = Some(Media::start_with_covers(cx.win, CHANGED));
    }

    fn told(&mut self, cx: &mut Cx<'_>, msg: u32) {
        if msg == TURNS {
            cx.redraw = true;
            return;
        }
        let now = self.media.as_ref().and_then(Media::current);
        let bytes = |n: &Option<NowPlaying>| n.as_ref().and_then(|n| n.cover.clone());
        let (before, after) = (bytes(&self.now), bytes(&now));
        self.now = now;
        if before != after {
            let pixels = after.and_then(|b| {
                let px = (240.0 * cx.scale).ceil() as u32;
                cx.kit.r.decode_bytes(&b, px).ok()
            });
            self.cover = pixels
                .as_ref()
                .and_then(|p| cx.kit.r.image_from_pixels(p, 96.0).ok());
            self.tell_record(Some(pixels.map(Arc::new)), true);
        }
        self.look(cx);
        cx.redraw = true;
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.look(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.look(cx);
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

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        look_controls(("white", "accent"), true)
            .into_iter()
            .filter(|c| !matches!(c, Control::Color { key: "mark", .. }))
            .collect()
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        let before = self.design;
        self.design = Design::read(cx.opts);
        self.ink = Ink::read(cx.opts, ("white", "accent", Shade::Soft));
        self.opts = cx.opts.clone();
        if self.design != before {
            self.begin(cx);
            // The cover once more, for the record.
            self.now = None;
            self.told(cx, CHANGED);
        }
        cx.redraw = true;
    }

    fn show_sample(&mut self, kit: &Kit) {
        self.now = Some(NowPlaying {
            title: "Murder of Crows".into(),
            artist: "The Night Flights".into(),
            playing: true,
            ..Default::default()
        });
        self.cover = sample_cover(kit);
    }
}
