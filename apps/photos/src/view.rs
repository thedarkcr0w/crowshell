//! Where the picture is on the stage: zoom, pan, and moving smoothly between two of them.
//! Pure geometry in DIPs.

use std::time::Instant;

use crow_render::Rect;

/// How long a zoom or a pan takes to settle, in milliseconds.
const GLIDE_MS: f32 = 170.0;

/// `scale` is DIPs per picture pixel; (`x`, `y`) is the picture's center measured from the
/// middle of the stage.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

impl View {
    /// Centered at its own size, before the picture is fitted.
    pub const HOME: Self = Self {
        scale: 1.0,
        x: 0.0,
        y: 0.0,
    };

    /// The whole picture, never enlarged past one picture pixel per device pixel.
    pub fn fit(pic: (u32, u32), stage: Rect, dpr: f32) -> Self {
        let s = (stage.w / pic.0.max(1) as f32)
            .min(stage.h / pic.1.max(1) as f32)
            .min(1.0 / dpr);
        Self {
            scale: s.max(1e-4),
            x: 0.0,
            y: 0.0,
        }
    }

    pub fn rect(&self, pic: (u32, u32), stage: Rect) -> Rect {
        let (w, h) = (pic.0 as f32 * self.scale, pic.1 as f32 * self.scale);
        Rect::new(
            stage.x + stage.w / 2.0 + self.x - w / 2.0,
            stage.y + stage.h / 2.0 + self.y - h / 2.0,
            w,
            h,
        )
    }

    /// Zoomed to `scale` with the picture point under `at` (canvas coordinates) staying there.
    pub fn zoomed(self, scale: f32, at: (f32, f32), stage: Rect) -> Self {
        let p = (
            at.0 - (stage.x + stage.w / 2.0),
            at.1 - (stage.y + stage.h / 2.0),
        );
        let k = scale / self.scale;
        Self {
            scale,
            x: p.0 - (p.0 - self.x) * k,
            y: p.1 - (p.1 - self.y) * k,
        }
    }

    /// Kept on the stage: centered where it is smaller, no gap at an edge where it is larger.
    pub fn clamped(self, pic: (u32, u32), stage: Rect) -> Self {
        let room = |size: f32, stage: f32| ((size - stage) / 2.0).max(0.0);
        let rx = room(pic.0 as f32 * self.scale, stage.w);
        let ry = room(pic.1 as f32 * self.scale, stage.h);
        Self {
            x: self.x.clamp(-rx, rx),
            y: self.y.clamp(-ry, ry),
            ..self
        }
    }

    /// `t` of the way to `to`: the scale moves evenly to the eye (geometrically), and the
    /// point both views share stays still.
    fn toward(self, to: Self, t: f32) -> Self {
        if t >= 1.0 {
            return to;
        }
        let scale = (self.scale.ln() * (1.0 - t) + to.scale.ln() * t).exp();
        let d = to.scale - self.scale;
        // The pan of a zoom about a point is linear in the scale, not in time.
        let f = if d.abs() > self.scale * 1e-3 {
            (scale - self.scale) / d
        } else {
            t
        };
        Self {
            scale,
            x: self.x + (to.x - self.x) * f,
            y: self.y + (to.y - self.y) * f,
        }
    }
}

/// The view shown and the one it is gliding to.
pub struct Motion {
    from: View,
    to: View,
    start: Option<Instant>,
}

impl Motion {
    pub fn at(v: View) -> Self {
        Self {
            from: v,
            to: v,
            start: None,
        }
    }

    pub fn now(&self) -> View {
        let Some(start) = self.start else {
            return self.to;
        };
        let t = (start.elapsed().as_secs_f32() * 1000.0 / GLIDE_MS).min(1.0);
        self.from.toward(self.to, 1.0 - (1.0 - t).powi(3))
    }

    /// Where it will come to rest.
    pub fn target(&self) -> View {
        self.to
    }

    pub fn jump(&mut self, v: View) {
        *self = Self::at(v);
    }

    /// Starts gliding to `v` from what is shown now (at once when `smooth` is off).
    pub fn glide(&mut self, v: View, smooth: bool) {
        if !smooth {
            return self.jump(v);
        }
        self.from = self.now();
        self.to = v;
        self.start = Some(Instant::now());
    }

    /// Still moving? Once this is false nothing needs redrawing.
    pub fn moving(&mut self) -> bool {
        if self
            .start
            .is_some_and(|s| s.elapsed().as_secs_f32() * 1000.0 >= GLIDE_MS)
        {
            self.start = None;
        }
        self.start.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: Rect = Rect::new(0.0, 40.0, 1000.0, 600.0);
    const PIC: (u32, u32) = (4000, 3000);

    #[test]
    fn fits_and_never_enlarges() {
        let v = View::fit(PIC, STAGE, 1.0);
        assert!((v.scale - 0.2).abs() < 1e-6);
        let r = v.rect(PIC, STAGE);
        assert!((r.x - 100.0).abs() < 1e-3 && (r.y - 40.0).abs() < 1e-3);
        assert_eq!(View::fit((50, 50), STAGE, 1.0).scale, 1.0);
        assert_eq!(View::fit((50, 50), STAGE, 2.0).scale, 0.5); // one device pixel each
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let v = View::fit(PIC, STAGE, 1.0);
        let at = (300.0, 200.0);
        let pic_point = |v: View| {
            let r = v.rect(PIC, STAGE);
            ((at.0 - r.x) / v.scale, (at.1 - r.y) / v.scale)
        };
        let z = v.zoomed(0.9, at, STAGE);
        let (a, b) = (pic_point(v), pic_point(z));
        assert!((a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1);
        // And at every moment on the way.
        for t in [0.1, 0.5, 0.8] {
            let m = pic_point(v.toward(z, t));
            assert!((a.0 - m.0).abs() < 1.0 && (a.1 - m.1).abs() < 1.0);
        }
    }

    #[test]
    fn stays_on_the_stage() {
        let v = View {
            scale: 0.2,
            x: 500.0,
            y: -900.0,
        }
        .clamped(PIC, STAGE);
        assert_eq!((v.x, v.y), (0.0, 0.0)); // fits: centered
        let v = View {
            scale: 1.0,
            x: 9000.0,
            y: 0.0,
        }
        .clamped(PIC, STAGE);
        assert_eq!(v.rect(PIC, STAGE).x, 0.0); // its left edge at the stage's
    }
}
