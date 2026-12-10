//! What can be done to a picture: turned, mirrored, straightened, cropped, made brighter. An
//! [`Edit`] is only the wish; it is done to a small copy while one looks, and once to the whole
//! picture when it is saved.

use crow_render::Pixels;

/// A part of the picture, in parts of 1 of its width and height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Crop {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Crop {
    pub const ALL: Self = Self {
        l: 0.0,
        t: 0.0,
        r: 1.0,
        b: 1.0,
    };

    /// The pixels it is of a picture: at least one.
    pub fn pixels(self, (w, h): (u32, u32)) -> (u32, u32, u32, u32) {
        let at = |v: f32, n: u32| (v.clamp(0.0, 1.0) * n as f32).round() as u32;
        let (l, t) = (
            at(self.l, w).min(w.saturating_sub(1)),
            at(self.t, h).min(h.saturating_sub(1)),
        );
        (
            l,
            t,
            at(self.r, w).max(l + 1).min(w),
            at(self.b, h).max(t + 1).min(h),
        )
    }

    /// The largest part with `ratio` (width by height, in pixels) of a picture of that size
    /// that fits into this one, in its middle.
    pub fn shaped(self, ratio: f32, (w, h): (u32, u32)) -> Self {
        // What one part of the height is of the width.
        let k = ratio * h as f32 / w.max(1) as f32;
        let (pw, ph) = (self.r - self.l, self.b - self.t);
        let nh = ph.min(pw / k);
        let nw = nh * k;
        let (cx, cy) = ((self.l + self.r) / 2.0, (self.t + self.b) / 2.0);
        Self {
            l: cx - nw / 2.0,
            t: cy - nh / 2.0,
            r: cx + nw / 2.0,
            b: cy + nh / 2.0,
        }
    }

    /// Moved, staying in the picture.
    pub fn moved(self, dx: f32, dy: f32) -> Self {
        // (Not `clamp`: rounding can make the room less than none.)
        let dx = dx.min(1.0 - self.r).max(-self.l);
        let dy = dy.min(1.0 - self.b).max(-self.t);
        Self {
            l: self.l + dx,
            t: self.t + dy,
            r: self.r + dx,
            b: self.b + dy,
        }
    }

    /// With the sides a grip has hold of dragged to (`x`, `y`): `gx` and `gy` are -1 (left or
    /// top), 1 (right or bottom) or 0. `k` keeps the shape: height times `k` is the width.
    pub fn dragged(self, (gx, gy): (i8, i8), x: f32, y: f32, k: Option<f32>) -> Self {
        const LEAST: f32 = 0.02;
        let mut c = self;
        // A part can be narrower than that already: of a panorama, a square.
        match gx {
            -1 => c.l = x.min(c.r - LEAST).max(0.0),
            1 => c.r = x.max(c.l + LEAST).min(1.0),
            _ => {}
        }
        match gy {
            -1 => c.t = y.min(c.b - LEAST).max(0.0),
            1 => c.b = y.max(c.t + LEAST).min(1.0),
            _ => {}
        }
        let Some(k) = k else { return c };
        let (w, h) = (c.r - c.l, c.b - c.t);
        // The sides that are not dragged stay; with one side only, the middle does.
        let h = match (gx, gy) {
            (0, _) => h,
            (_, 0) => w / k,
            _ => h.max(w / k),
        };
        let room = |g: i8, from: f32, to: f32| match g {
            -1 => to,
            1 => 1.0 - from,
            _ => 2.0 * ((from + to) / 2.0).min(1.0 - (from + to) / 2.0),
        };
        let h = h
            .min(room(gy, self.t, self.b))
            .min(room(gx, self.l, self.r) / k);
        let w = h * k;
        let place = |g: i8, from: f32, to: f32, n: f32| match g {
            -1 => (to - n, to),
            1 => (from, from + n),
            _ => ((from + to - n) / 2.0, (from + to + n) / 2.0),
        };
        (c.l, c.r) = place(gx, self.l, self.r, w);
        (c.t, c.b) = place(gy, self.t, self.b, h);
        c
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Edit {
    /// Quarter turns clockwise, and then mirrored left to right.
    pub turns: u8,
    pub mirror: bool,
    /// Degrees clockwise; the picture grows so that no corner is empty.
    pub angle: f32,
    pub crop: Crop,
    /// -1 to 1.
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub warmth: f32,
    /// How wide it becomes, when it is another size than it was.
    pub width: Option<u32>,
}

impl Default for Edit {
    fn default() -> Self {
        Self {
            turns: 0,
            mirror: false,
            angle: 0.0,
            crop: Crop::ALL,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            warmth: 0.0,
            width: None,
        }
    }
}

impl Edit {
    /// What was chosen is turned a quarter clockwise with the picture.
    pub fn turn(&mut self, clockwise: bool) {
        let by = if clockwise != self.mirror { 1 } else { 3 };
        self.turns = (self.turns + by) % 4;
        let c = self.crop;
        self.crop = if clockwise {
            Crop {
                l: 1.0 - c.b,
                t: c.l,
                r: 1.0 - c.t,
                b: c.r,
            }
        } else {
            Crop {
                l: c.t,
                t: 1.0 - c.r,
                r: c.b,
                b: 1.0 - c.l,
            }
        };
        self.width = None;
    }

    /// Left becomes right.
    pub fn mirror(&mut self) {
        self.mirror = !self.mirror;
        self.angle = -self.angle;
        (self.crop.l, self.crop.r) = (1.0 - self.crop.r, 1.0 - self.crop.l);
    }

    /// Top becomes bottom.
    pub fn flip(&mut self) {
        self.turns = (self.turns + 2) % 4;
        self.mirror = !self.mirror;
        self.angle = -self.angle;
        (self.crop.t, self.crop.b) = (1.0 - self.crop.b, 1.0 - self.crop.t);
    }

    /// The size of a whole picture after it was turned.
    pub fn turned_size(&self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }

    /// The size of what is left of it, before it is made another size.
    pub fn cropped_size(&self, full: (u32, u32)) -> (u32, u32) {
        let (l, t, r, b) = self.crop.pixels(self.turned_size(full));
        (r - l, b - t)
    }

    /// The size it is saved in.
    pub fn size(&self, full: (u32, u32)) -> (u32, u32) {
        let (w, h) = self.cropped_size(full);
        match self.width {
            Some(to) => {
                let high = f64::from(h) * f64::from(to) / f64::from(w);
                (to, (high.round() as u32).max(1))
            }
            None => (w, h),
        }
    }

    /// Turned and mirrored.
    pub fn oriented(&self, p: &Pixels) -> Pixels {
        let (w, h) = (p.width as usize, p.height as usize);
        let (tw, th) = self.turned_size((p.width, p.height));
        let src = p.data.as_chunks::<4>().0;
        let mut data = vec![0u8; p.data.len()];
        for (ty, row) in data.chunks_exact_mut(tw as usize * 4).enumerate() {
            for (tx, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let tx = if self.mirror {
                    tw as usize - 1 - tx
                } else {
                    tx
                };
                let (x, y) = match self.turns {
                    0 => (tx, ty),
                    1 => (ty, h - 1 - tx),
                    2 => (w - 1 - tx, h - 1 - ty),
                    _ => (w - 1 - ty, tx),
                };
                *px = src[y * w + x];
            }
        }
        Pixels {
            width: tw,
            height: th,
            data,
        }
    }

    /// The part `crop` of a turned picture, straightened.
    pub fn straightened(&self, p: &Pixels, crop: Crop) -> Pixels {
        let (l, t, r, b) = crop.pixels((p.width, p.height));
        let (tw, th) = (r - l, b - t);
        let mut data = vec![0u8; tw as usize * th as usize * 4];
        let src = p.data.as_chunks::<4>().0;
        let w = p.width as usize;
        if self.angle == 0.0 {
            for (y, row) in data.chunks_exact_mut(tw as usize * 4).enumerate() {
                let from = ((t as usize + y) * w + l as usize) * 4;
                row.copy_from_slice(&p.data[from..from + row.len()]);
            }
        } else {
            let (fw, fh) = (p.width as f32, p.height as f32);
            let (sin, cos) = self.angle.to_radians().sin_cos();
            let grown = growth((fw, fh), self.angle);
            let (cx, cy) = (fw / 2.0, fh / 2.0);
            rows(&mut data, tw as usize, |y, row| {
                let qy = (t as usize + y) as f32 + 0.5 - cy;
                for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let qx = (l as usize + x) as f32 + 0.5 - cx;
                    // Undo the turn and the growing.
                    let sx = (qx * cos + qy * sin) / grown + cx - 0.5;
                    let sy = (qy * cos - qx * sin) / grown + cy - 0.5;
                    *px = between(src, (w, p.height as usize), sx, sy);
                }
            });
        }
        Pixels {
            width: tw,
            height: th,
            data,
        }
    }

    /// Whether colors change.
    fn toned(&self) -> bool {
        [self.brightness, self.contrast, self.saturation, self.warmth]
            .iter()
            .any(|v| *v != 0.0)
    }

    /// Gives every pixel its color.
    pub fn tone(&self, p: &mut Pixels) {
        if !self.toned() || p.width == 0 {
            return;
        }
        let power = 2f32.powf(-self.brightness * 1.2);
        let steep = if self.contrast >= 0.0 {
            1.0 + self.contrast
        } else {
            1.0 + self.contrast * 0.8
        };
        let curve = |gain: f32| -> [f32; 256] {
            core::array::from_fn(|i| {
                let x = (i as f32 / 255.0 * gain).min(1.0).powf(power);
                ((x - 0.5) * steep + 0.5).clamp(0.0, 1.0) * 255.0
            })
        };
        // Blue, green, red.
        let lut = [
            curve(1.0 - 0.18 * self.warmth),
            curve(1.0),
            curve(1.0 + 0.18 * self.warmth),
        ];
        let much = 1.0 + self.saturation;
        rows(&mut p.data, p.width as usize, |_, row| {
            for px in row.as_chunks_mut::<4>().0 {
                let v: [f32; 3] = core::array::from_fn(|i| lut[i][usize::from(px[i])]);
                let gray = 0.0722 * v[0] + 0.7152 * v[1] + 0.2126 * v[2];
                for (c, v) in px.iter_mut().zip(v) {
                    *c = (gray + (v - gray) * much + 0.5).clamp(0.0, 255.0) as u8;
                }
                // Never more than the part that is there: the colors are premultiplied.
                let most = px[3];
                for c in px.iter_mut().take(3) {
                    *c = (*c).min(most);
                }
            }
        });
    }

    /// All of it, but the size.
    pub fn apply(&self, p: &Pixels) -> Pixels {
        let turned;
        let p = if self.turns == 0 && !self.mirror {
            p
        } else {
            turned = self.oriented(p);
            &turned
        };
        let mut out = self.straightened(p, self.crop);
        self.tone(&mut out);
        out
    }
}

/// How much larger a picture must be so that it fills its own frame when it is turned.
pub fn growth((w, h): (f32, f32), angle: f32) -> f32 {
    let (sin, cos) = angle.to_radians().sin_cos();
    let (sin, cos) = (sin.abs(), cos.abs());
    (cos + h / w * sin).max(cos + w / h * sin)
}

/// The color between the pixels around a point.
fn between(src: &[[u8; 4]], (w, h): (usize, usize), x: f32, y: f32) -> [u8; 4] {
    let (fx, fy) = (x.floor(), y.floor());
    let (ax, ay) = (x - fx, y - fy);
    let at = |x: f32, y: f32| {
        let x = (x.max(0.0) as usize).min(w - 1);
        let y = (y.max(0.0) as usize).min(h - 1);
        src[y * w + x]
    };
    let four = [
        (at(fx, fy), (1.0 - ax) * (1.0 - ay)),
        (at(fx + 1.0, fy), ax * (1.0 - ay)),
        (at(fx, fy + 1.0), (1.0 - ax) * ay),
        (at(fx + 1.0, fy + 1.0), ax * ay),
    ];
    core::array::from_fn(|i| {
        let v: f32 = four.iter().map(|(c, k)| f32::from(c[i]) * k).sum();
        (v + 0.5) as u8
    })
}

/// Does `f` to every row of `w` pixels, several at a time.
fn rows(data: &mut [u8], w: usize, f: impl Fn(usize, &mut [u8]) + Sync) {
    if w == 0 || data.is_empty() {
        return;
    }
    let n = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let high = data.len() / (w * 4);
    let each = high.div_ceil(n).max(64);
    std::thread::scope(|s| {
        for (i, part) in data.chunks_mut(each * w * 4).enumerate() {
            let f = &f;
            let mut work = move || {
                for (y, row) in part.chunks_exact_mut(w * 4).enumerate() {
                    f(i * each + y, row);
                }
            };
            if each >= high {
                work();
            } else {
                s.spawn(work);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cropping this way and that stays in the picture, whatever its shape.
    #[test]
    fn cropping_holds_out() {
        let mut x = 0x9E37_79B9u32;
        let mut next = move |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x % n
        };
        for _ in 0..4000 {
            let size = (1 + next(9000), 1 + next(9000));
            let size = match next(4) {
                0 => (size.0, 1 + size.1 % 40),
                1 => (1 + size.0 % 40, size.1),
                _ => size,
            };
            let mut e = Edit::default();
            for _ in 0..12 {
                let ratio = [1.0, 1.5, 16.0 / 9.0, 0.8][next(4) as usize];
                let k = ratio * size.1 as f32 / size.0 as f32;
                let at = |n: u32| n as f32 / 100.0 - 0.5;
                let (px, py) = (at(next(200)), at(next(200)));
                let grip = (next(3) as i8 - 1, next(3) as i8 - 1);
                match next(6) {
                    0 => e.crop = e.crop.shaped(ratio, size),
                    1 => e.crop = e.crop.moved(px, py),
                    2 => e.crop = e.crop.dragged(grip, px, py, None),
                    3 => e.crop = e.crop.dragged(grip, px, py, Some(k)),
                    4 => e.turn(next(2) == 0),
                    _ => e.mirror(),
                }
                let c = e.crop;
                let (w, h) = e.turned_size(size);
                let (l, t, r, b) = c.pixels((w, h));
                assert!(l < r && t < b && r <= w && b <= h, "{c:?} of {size:?}");
                assert!(c.l > -0.01 && c.r < 1.01 && c.l <= c.r, "{c:?}");
            }
        }
    }

    /// Pixels numbered from 1 in their blue byte.
    fn numbered(w: u32, h: u32) -> Pixels {
        Pixels {
            width: w,
            height: h,
            data: (1..=w * h).flat_map(|n| [n as u8, 0, 0, 255]).collect(),
        }
    }

    fn blues(p: &Pixels) -> Vec<u8> {
        p.data.as_chunks::<4>().0.iter().map(|c| c[0]).collect()
    }

    fn near(a: Crop, b: Crop) -> bool {
        [(a.l, b.l), (a.t, b.t), (a.r, b.r), (a.b, b.b)]
            .iter()
            .all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn turns_and_mirrors_in_any_order() {
        // 1 2 3
        // 4 5 6
        let p = numbered(3, 2);
        let mut e = Edit::default();
        e.turn(true);
        assert_eq!(blues(&e.apply(&p)), [4, 1, 5, 2, 6, 3]);
        e.mirror();
        assert_eq!(blues(&e.apply(&p)), [1, 4, 2, 5, 3, 6]);
        // What is seen is what turns: not the picture as it was.
        e.turn(true);
        assert_eq!(blues(&e.apply(&p)), [3, 2, 1, 6, 5, 4]);
        e.flip();
        assert_eq!(blues(&e.apply(&p)), [6, 5, 4, 3, 2, 1]);
        e.turn(false);
        e.turn(true);
        assert_eq!(blues(&e.apply(&p)), [6, 5, 4, 3, 2, 1]);
    }

    #[test]
    fn crops_what_was_chosen_however_it_is_turned() {
        let p = numbered(4, 2);
        let mut e = Edit {
            crop: Crop {
                l: 0.0,
                t: 0.0,
                r: 0.5,
                b: 0.5,
            },
            ..Default::default()
        };
        assert_eq!(blues(&e.apply(&p)), [1, 2]);
        e.turn(true);
        assert_eq!(blues(&e.apply(&p)), [1, 2]); // upright now: 1 above 2
        assert_eq!(e.cropped_size((4, 2)), (1, 2));
        e.turn(false);
        e.flip();
        assert_eq!(blues(&e.apply(&p)), [1, 2]);
        e.width = Some(8);
        assert_eq!(e.size((4, 2)), (8, 4));
    }

    #[test]
    fn straightening_leaves_no_corner_empty() {
        let p = Pixels {
            width: 60,
            height: 40,
            data: [9, 9, 9, 255].repeat(60 * 40),
        };
        for angle in [-45.0, -3.0, 0.5, 20.0, 45.0] {
            let e = Edit {
                angle,
                ..Default::default()
            };
            let out = e.apply(&p);
            assert_eq!((out.width, out.height), (60, 40));
            assert!(out.data.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
            // And nothing is taken from beyond the picture's edge.
            let (fw, fh) = (60.0f32, 40.0f32);
            let (sin, cos) = angle.to_radians().sin_cos();
            let g = growth((fw, fh), angle);
            let (x, y) = (fw / 2.0, fh / 2.0);
            for (x, y) in [(x, y), (-x, y), (x, -y), (-x, -y)] {
                assert!(((x * cos + y * sin) / g).abs() <= fw / 2.0 + 1e-3);
                assert!(((y * cos - x * sin) / g).abs() <= fh / 2.0 + 1e-3);
            }
        }
    }

    #[test]
    fn colors() {
        let gray = |e: &Edit, v: u8| {
            let mut p = Pixels {
                width: 1,
                height: 1,
                data: vec![v, v, v, 255],
            };
            e.tone(&mut p);
            p.data
        };
        let with = |f: fn(&mut Edit)| {
            let mut e = Edit::default();
            f(&mut e);
            e
        };
        assert_eq!(gray(&Edit::default(), 77), [77, 77, 77, 255]);
        let bright = with(|e| e.brightness = 0.5);
        assert!(gray(&bright, 100)[0] > 120);
        assert_eq!(gray(&bright, 0)[0], 0);
        assert_eq!(gray(&bright, 255)[0], 255);
        let hard = with(|e| e.contrast = 1.0);
        assert!(gray(&hard, 60)[0] < 60 && gray(&hard, 200)[0] > 200);
        let warm = with(|e| e.warmth = 1.0);
        let v = gray(&warm, 100);
        assert!(v[2] > 110 && v[0] < 90);
        let mut p = Pixels {
            width: 2,
            height: 1,
            data: vec![200, 10, 10, 255, 20, 20, 20, 30],
        };
        with(|e| {
            e.saturation = -1.0;
            e.brightness = 1.0;
        })
        .tone(&mut p);
        assert!(p.data[0] == p.data[1] && p.data[1] == p.data[2]); // no color left
        assert!(p.data[4] <= 30); // see-through stays so
    }

    #[test]
    fn crop_keeps_its_shape_and_stays_inside() {
        let full = (400, 200);
        let square = Crop::ALL.shaped(1.0, full);
        assert!(near(
            square,
            Crop {
                l: 0.25,
                t: 0.0,
                r: 0.75,
                b: 1.0
            }
        ));
        let k = Some(0.5); // a square, in parts of a picture twice as wide as high
        let c = square.dragged((1, 1), 0.5, 0.2, k);
        assert!(((c.r - c.l) * 400.0 - (c.b - c.t) * 200.0).abs() < 0.1);
        assert!((c.l, c.t) == (0.25, 0.0) && c.b <= 1.0);
        // Far out, it stops at the edge.
        let c = square.dragged((1, 1), 9.0, 9.0, k);
        assert!(c.b <= 1.0001 && c.r <= 1.0001);
        let c = square.dragged((-1, 0), -5.0, 0.0, k);
        assert!(c.l >= -1e-4 && c.b <= 1.0001 && c.t >= -1e-4);
        assert_eq!(Crop::ALL.dragged((-1, 0), 2.0, 0.0, None).l, 0.98);
        assert!(near(square.moved(5.0, 5.0), square.moved(0.25, 0.0)));
        assert_eq!(
            Crop {
                l: 1.0,
                t: 1.0,
                r: 1.0,
                b: 1.0
            }
            .pixels((10, 10)),
            (9, 9, 10, 10)
        );
    }
}
