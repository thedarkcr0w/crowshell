//! Points, matrices and chance: as much of them as screen savers need.

pub type V3 = [f32; 3];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn times(a: V3, k: f32) -> V3 {
    a.map(|x| x * k)
}

pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn unit(a: V3) -> V3 {
    times(a, 1.0 / dot(a, a).sqrt().max(1e-6))
}

/// A matrix by rows; it is applied to a column (x, y, z, 1).
pub type M4 = [[f32; 4]; 4];

pub fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|i| a[r][i] * b[i][c]).sum()))
}

/// Seen from `eye`, looking at `at`: x to the right, y up, z away.
pub fn look(eye: V3, at: V3) -> M4 {
    let z = unit(sub(at, eye));
    let x = unit(cross([0.0, 1.0, 0.0], z));
    let y = cross(z, x);
    let row = |a: V3| [a[0], a[1], a[2], -dot(a, eye)];
    [row(x), row(y), row(z), [0.0, 0.0, 0.0, 1.0]]
}

/// Farther things are smaller: `angle` from the bottom to the top of the picture.
pub fn perspective(angle: f32, aspect: f32, near: f32, far: f32) -> M4 {
    let h = 1.0 / (angle / 2.0).tan();
    let q = far / (far - near);
    [
        [h / aspect, 0.0, 0.0, 0.0],
        [0.0, h, 0.0, 0.0],
        [0.0, 0.0, q, -q * near],
        [0.0, 0.0, 1.0, 0.0],
    ]
}

/// Turned about the upright axis, then tilted.
pub fn turn(yaw: f32, pitch: f32) -> impl Fn(V3) -> V3 {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    move |p| {
        let (x, z) = (p[0] * cy + p[2] * sy, p[2] * cy - p[0] * sy);
        [x, p[1] * cp - z * sp, p[1] * sp + z * cp]
    }
}

/// A color of the rainbow: `h` from 0 to 1, `s` how colorful, `v` how bright.
pub fn hsv(h: f32, s: f32, v: f32) -> V3 {
    let f = |n: f32| {
        let k = (n + h.rem_euclid(1.0) * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// Chance.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// From `a` up to `b`.
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * ((self.roll() >> 40) as f32 / (1u64 << 24) as f32)
    }

    /// Any way around a circle.
    pub fn angle(&mut self) -> f32 {
        self.range(0.0, std::f32::consts::TAU)
    }

    /// One of the numbers below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.roll() >> 33) as usize % n.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_go_around() {
        assert_eq!(hsv(0.0, 1.0, 1.0), [1.0, 0.0, 0.0]);
        let g = hsv(1.0 / 3.0, 1.0, 1.0);
        assert!(g[1] > 0.99 && g[0] < 0.01 && g[2] < 0.01);
        assert_eq!(hsv(0.7, 0.0, 0.5), [0.5; 3]);
    }

    #[test]
    fn what_is_looked_at_is_in_the_middle() {
        let m = mul(
            &perspective(1.0, 1.5, 0.1, 100.0),
            &look([1.0, 2.0, -9.0], [0.5, 0.0, 3.0]),
        );
        let p = [0.5, 0.0, 3.0, 1.0f32];
        let v: Vec<f32> = m
            .iter()
            .map(|r| r.iter().zip(p).map(|(a, b)| a * b).sum())
            .collect();
        assert!(v[0].abs() < 1e-4 && v[1].abs() < 1e-4 && v[3] > 0.0);
        assert!((0.0..1.0).contains(&(v[2] / v[3])));
    }

    #[test]
    fn dice_are_fair() {
        let mut d = Dice::new(3);
        let mut seen = [0; 6];
        (0..6000).for_each(|_| seen[d.below(6)] += 1);
        assert!(seen.iter().all(|n| (800..1200).contains(n)), "{seen:?}");
        assert!((0..1000).all(|_| (2.0..3.0).contains(&d.range(2.0, 3.0))));
    }
}
