//! Curves: how fast a fan runs at a temperature, and how it gets there without hunting up
//! and down.

/// Degrees a point of a curve can be at.
pub const DEGREES: std::ops::RangeInclusive<u8> = 20..=100;
/// Points a curve can have.
pub const POINTS: std::ops::RangeInclusive<usize> = 2..=8;

/// How quickly a fan follows its temperature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Response {
    Quick,
    #[default]
    Normal,
    Calm,
}

impl Response {
    pub const ALL: [Self; 3] = [Self::Calm, Self::Normal, Self::Quick];

    pub fn label(self) -> &'static str {
        match self {
            Self::Quick => "Quickly",
            Self::Normal => "Normally",
            Self::Calm => "Calmly",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Normal => "normal",
            Self::Calm => "calm",
        }
    }

    /// Degrees it has to get cooler before the fan slows down.
    pub fn hysteresis(self) -> f32 {
        match self {
            Self::Quick => 2.0,
            Self::Normal => 3.0,
            Self::Calm => 5.0,
        }
    }

    /// Percent it speeds up and slows down by, at most, each time.
    fn steps(self) -> (f32, f32) {
        match self {
            Self::Quick => (100.0, 10.0),
            Self::Normal => (15.0, 4.0),
            Self::Calm => (8.0, 2.0),
        }
    }
}

/// A speed for every temperature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Curve {
    /// The temperature's id.
    pub source: String,
    pub response: Response,
    /// (degrees, percent): hotter is never slower.
    points: Vec<(u8, u8)>,
}

/// Ready-made curves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Quiet,
    Balanced,
    Cool,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::Quiet, Self::Balanced, Self::Cool];

    pub fn label(self) -> &'static str {
        match self {
            Self::Quiet => "Quiet",
            Self::Balanced => "Balanced",
            Self::Cool => "Cool",
        }
    }

    pub fn points(self) -> &'static [(u8, u8)] {
        match self {
            Self::Quiet => &[(40, 25), (60, 35), (75, 60), (88, 100)],
            Self::Balanced => &[(35, 30), (50, 40), (65, 60), (75, 80), (85, 100)],
            Self::Cool => &[(30, 40), (45, 55), (60, 80), (72, 100)],
        }
    }
}

impl Curve {
    pub fn new(source: &str, preset: Preset) -> Self {
        Self {
            source: source.into(),
            response: Response::default(),
            points: preset.points().to_vec(),
        }
    }

    pub fn points(&self) -> &[(u8, u8)] {
        &self.points
    }

    /// The preset it is, if it was not changed.
    pub fn preset(&self) -> Option<Preset> {
        Preset::ALL.into_iter().find(|p| p.points() == self.points)
    }

    pub fn set_preset(&mut self, p: Preset) {
        self.points = p.points().to_vec();
    }

    /// The speed at `t` degrees.
    pub fn at(&self, t: f32) -> f32 {
        let p: Vec<(f32, f32)> = self
            .points
            .iter()
            .map(|&(t, v)| (f32::from(t), f32::from(v)))
            .collect();
        let (Some(first), Some(last)) = (p.first(), p.last()) else {
            return 100.0;
        };
        // Not a number: as hot as can be.
        if t.is_nan() || t >= last.0 {
            return last.1;
        }
        if t <= first.0 {
            return first.1;
        }
        let i = p.iter().position(|q| q.0 > t).unwrap_or(p.len() - 1);
        let (a, b) = (p[i - 1], p[i]);
        a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0)
    }

    /// Moves point `i`, as far as its neighbours let it.
    pub fn move_point(&mut self, i: usize, (t, v): (u8, u8)) {
        if i >= self.points.len() {
            return;
        }
        let (mut low, mut high) = ((*DEGREES.start(), 0), (*DEGREES.end(), 100));
        if i > 0 {
            let (t, v) = self.points[i - 1];
            low = (t + 1, v);
        }
        if let Some(&(t, v)) = self.points.get(i + 1) {
            high = (t - 1, v);
        }
        self.points[i] = (t.clamp(low.0, high.0), v.clamp(low.1, high.1));
    }

    /// A point more, which is where the curve is at `t` degrees; which one it is. `None` when
    /// there are enough, or one is there already.
    pub fn add_point(&mut self, t: u8) -> Option<usize> {
        let taken = self.points.iter().any(|p| p.0 == t);
        if taken || !DEGREES.contains(&t) || self.points.len() >= *POINTS.end() {
            return None;
        }
        let v = self.at(f32::from(t)).round() as u8;
        let i = self.points.iter().take_while(|p| p.0 < t).count();
        self.points.insert(i, (t, v));
        Some(i)
    }

    pub fn remove_point(&mut self, i: usize) -> bool {
        let ok = i < self.points.len() && self.points.len() > *POINTS.start();
        if ok {
            self.points.remove(i);
        }
        ok
    }

    /// "gpu0-core normal 40:30 80:100"
    pub fn to_text(&self) -> String {
        let mut out = format!("{} {}", self.source, self.response.key());
        for (t, v) in &self.points {
            out.push_str(&format!(" {t}:{v}"));
        }
        out
    }

    /// `None` unless it makes sense: a curve that goes down as it gets hotter does not.
    pub fn parse(s: &str) -> Option<Self> {
        let mut words = s.split_whitespace();
        let source = words.next()?.to_string();
        let response = words.next()?;
        let response = Response::ALL.into_iter().find(|r| r.key() == response)?;
        let points = words
            .map(|w| {
                let (t, v) = w.split_once(':')?;
                Some((t.parse().ok()?, v.parse().ok()?))
            })
            .collect::<Option<Vec<(u8, u8)>>>()?;
        let sane = POINTS.contains(&points.len())
            && points.iter().all(|p| DEGREES.contains(&p.0) && p.1 <= 100)
            && points
                .windows(2)
                .all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1);
        sane.then_some(Self {
            source,
            response,
            points,
        })
    }
}

/// Follows a curve without hunting: a fan speeds up soon, slows down late and never jumps.
#[derive(Clone, Debug, Default)]
pub struct Ramp {
    /// The temperature that counts.
    heat: Option<f32>,
    speed: f32,
}

impl Ramp {
    /// The temperature is `t` now: how fast the fan runs.
    pub fn next(&mut self, curve: &Curve, t: f32) -> u8 {
        let slack = curve.response.hysteresis();
        let Some(heat) = self.heat else {
            self.heat = Some(t);
            self.speed = curve.at(t);
            return self.speed.round() as u8;
        };
        // It counts at once when it gets hotter, and only past the slack when cooler.
        let heat = heat.clamp(t, t + slack);
        self.heat = Some(heat);
        let (up, down) = curve.response.steps();
        self.speed = curve
            .at(heat)
            .clamp(self.speed - down, self.speed + up)
            .clamp(0.0, 100.0);
        self.speed.round() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(points: &[(u8, u8)]) -> Curve {
        Curve {
            source: "x".into(),
            response: Response::Quick,
            points: points.to_vec(),
        }
    }

    #[test]
    fn speeds_between_points() {
        let c = curve(&[(40, 30), (60, 50), (80, 100)]);
        assert_eq!(c.at(10.0), 30.0);
        assert_eq!(c.at(50.0), 40.0);
        assert_eq!(c.at(60.0), 50.0);
        assert_eq!(c.at(70.0), 75.0);
        assert_eq!(c.at(99.0), 100.0);
        assert_eq!(c.at(f32::NAN), 100.0);
    }

    #[test]
    fn presets_are_sane() {
        for p in Preset::ALL {
            let c = Curve::new("gpu0-core", p);
            assert_eq!(Curve::parse(&c.to_text()), Some(c.clone()));
            assert_eq!(c.preset(), Some(p));
            assert_eq!(c.at(100.0), 100.0, "full speed when it is hot");
            assert!(c.points()[0].1 >= crate::FLOOR);
        }
    }

    #[test]
    fn nonsense_is_refused() {
        for bad in [
            "",
            "x",
            "x normal",
            "x normal 40:30",
            "x normal 40:30 80:20",      // slower when hotter
            "x normal 80:30 40:100",     // the wrong way round
            "x normal 40:30 40:50",      // two at once
            "x normal 40:30 80:120",     // too fast
            "x normal 5:30 80:100",      // too cold
            "x slow 40:30 80:100",       // no such response
            "x normal 40:30 80",         // half a point
            "x normal 40:30 80:100 9.5", // not a point
        ] {
            assert_eq!(Curve::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn points_keep_their_order() {
        let mut c = curve(&[(40, 30), (60, 50), (80, 90)]);
        c.move_point(1, (90, 99));
        assert_eq!(c.points(), [(40, 30), (79, 90), (80, 90)]);
        c.move_point(1, (0, 0));
        assert_eq!(c.points(), [(40, 30), (41, 30), (80, 90)]);
        c.move_point(0, (0, 0));
        assert_eq!(c.points()[0], (20, 0));
        c.move_point(9, (50, 50)); // none there
        let mut c = curve(&[(40, 30), (60, 50)]);
        assert_eq!(c.add_point(50), Some(1));
        assert_eq!(c.points(), [(40, 30), (50, 40), (60, 50)]);
        assert_eq!(c.add_point(50), None);
        assert!(c.remove_point(0));
        assert!(!c.remove_point(0), "two stay");
        for t in 61..80 {
            c.add_point(t);
        }
        assert_eq!(c.points().len(), 8);
    }

    #[test]
    fn slows_down_late() {
        let c = curve(&[(40, 30), (90, 80)]); // a percent a degree, 2 degrees of slack
        let mut r = Ramp::default();
        assert_eq!(r.next(&c, 50.0), 40);
        assert_eq!(r.next(&c, 55.0), 45, "hotter counts at once");
        assert_eq!(r.next(&c, 54.0), 45);
        assert_eq!(r.next(&c, 53.0), 45, "within the slack");
        assert_eq!(r.next(&c, 55.0), 45, "no hunting");
        assert_eq!(r.next(&c, 50.0), 42);
    }

    #[test]
    fn never_jumps() {
        let mut c = curve(&[(40, 20), (90, 100)]);
        c.response = Response::Normal;
        let mut r = Ramp::default();
        assert_eq!(r.next(&c, 40.0), 20);
        assert_eq!(r.next(&c, 95.0), 35);
        assert_eq!(r.next(&c, 95.0), 50);
        let up: Vec<u8> = (0..5).map(|_| r.next(&c, 95.0)).collect();
        assert_eq!(up, [65, 80, 95, 100, 100]);
        assert_eq!(r.next(&c, 30.0), 96);
        assert_eq!(r.next(&c, 30.0), 92);
    }
}
