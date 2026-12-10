//! CrowShell's Magnifier and color filters: `%LOCALAPPDATA%\CrowShell\magnifier.ini`, written
//! by `crowshell-magnifier` and Settings.

use std::path::PathBuf;

/// What a color filter does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Filter {
    #[default]
    Gray,
    Inverted,
    GrayInverted,
    /// For eyes that see little green, red or blue.
    GreenWeak,
    RedWeak,
    BlueWeak,
}

impl Filter {
    /// What the file calls them, and people.
    pub const ALL: [(Filter, &'static str, &'static str); 6] = [
        (Filter::Gray, "gray", "Grayscale"),
        (Filter::Inverted, "inverted", "Inverted"),
        (Filter::GrayInverted, "gray-inverted", "Grayscale, inverted"),
        (Filter::GreenWeak, "green", "Red-green (green weak)"),
        (Filter::RedWeak, "red", "Red-green (red weak)"),
        (Filter::BlueWeak, "blue", "Blue-yellow"),
    ];

    /// It can be stronger or weaker.
    pub fn graded(self) -> bool {
        !matches!(self, Filter::Inverted | Filter::GrayInverted)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Magnifier {
    /// How much it enlarges, in percent (what it was the last time).
    pub zoom: u32,
    /// How much larger or smaller at a time, in percent.
    pub step: u32,
    /// A lens instead of the whole screen; its size (0 to 100) and shape.
    pub lens: bool,
    pub lens_size: u32,
    pub round: bool,
    /// Colors are inverted in what is enlarged.
    pub inverted: bool,
    /// The pointer stays in the middle.
    pub centered: bool,
    /// Follows the text cursor.
    pub typing: bool,
    pub smooth: bool,
    /// The colors of the whole screen are filtered.
    pub filter_on: bool,
    pub filter: Filter,
    /// 0 to 100.
    pub strength: u32,
}

impl Default for Magnifier {
    fn default() -> Self {
        Self {
            zoom: 200,
            step: 100,
            lens: false,
            lens_size: 40,
            round: true,
            inverted: false,
            centered: false,
            typing: true,
            smooth: true,
            filter_on: false,
            filter: Filter::Gray,
            strength: 100,
        }
    }
}

/// Percent.
pub const STEPS: [u32; 5] = [10, 25, 50, 100, 200];
pub const MOST: u32 = 1600;

impl Magnifier {
    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("magnifier.ini"))
    }

    /// Reads `key = value` lines; what is missing or wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut m = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            let flag = |now: bool| match v {
                "true" => true,
                "false" => false,
                _ => now,
            };
            let number =
                |now: u32, a: u32, b: u32| v.parse::<u32>().map_or(now, |n| n.clamp(a, b));
            match k.trim() {
                "zoom" => m.zoom = number(m.zoom, 110, MOST),
                "step" => m.step = number(m.step, 5, 400),
                "lens" => m.lens = flag(m.lens),
                "lens.size" => m.lens_size = number(m.lens_size, 0, 100),
                "lens.round" => m.round = flag(m.round),
                "inverted" => m.inverted = flag(m.inverted),
                "centered" => m.centered = flag(m.centered),
                "typing" => m.typing = flag(m.typing),
                "smooth" => m.smooth = flag(m.smooth),
                "filter" => m.filter_on = flag(m.filter_on),
                "filter.kind" => {
                    let found = Filter::ALL.iter().find(|f| f.1 == v);
                    m.filter = found.map_or(m.filter, |f| f.0);
                }
                "filter.strength" => m.strength = number(m.strength, 0, 100),
                _ => {}
            }
        }
        m
    }

    pub fn to_text(&self) -> String {
        let kind = Filter::ALL.iter().find(|f| f.0 == self.filter);
        format!(
            "zoom = {}\nstep = {}\nlens = {}\nlens.size = {}\nlens.round = {}\ninverted = {}\n\
             centered = {}\ntyping = {}\nsmooth = {}\nfilter = {}\nfilter.kind = {}\n\
             filter.strength = {}\n",
            self.zoom,
            self.step,
            self.lens,
            self.lens_size,
            self.round,
            self.inverted,
            self.centered,
            self.typing,
            self.smooth,
            self.filter_on,
            kind.map_or("", |f| f.1),
            self.strength,
        )
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(p, self.to_text())
    }

    /// One step larger or smaller than `now` (percent, 100: as it is). Going up starts from
    /// where it was left the last time.
    pub fn stepped(&self, now: u32, larger: bool) -> u32 {
        match (now <= 100, larger) {
            (true, true) => self.zoom.max(100 + self.step).min(MOST),
            (true, false) => 100,
            (_, true) => (now + self.step).min(MOST),
            (_, false) => now.saturating_sub(self.step).max(100),
        }
    }

    /// What becomes of the colors of the whole screen: `out[j]` is the sum of
    /// `in[i] * m[i * 5 + j]` for red, green, blue, alpha and 1.
    pub fn screen_colors(&self) -> [f32; 25] {
        if self.filter_on {
            colors(self.filter, self.strength as f32 / 100.0)
        } else {
            colors(Filter::Gray, 0.0)
        }
    }
}

/// How one sees who lacks one kind of cone (Machado, Oliveira and Fernandes 2009, severity 1:
/// "A Physiologically-based Model for Simulation of Color Vision Deficiency").
const NO_RED: [[f32; 3]; 3] = [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
];
const NO_GREEN: [[f32; 3]; 3] = [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.01182, 0.04294, 0.968881],
];
const NO_BLUE: [[f32; 3]; 3] = [
    [1.255528, -0.076749, -0.178779],
    [-0.078411, 0.930809, 0.147602],
    [0.004733, 0.691367, 0.3039],
];

/// The matrix of a filter, as strong as `s` (0 to 1).
pub fn colors(f: Filter, s: f32) -> [f32; 25] {
    // Rows are what comes out, as one writes it down; turned over at the end.
    let mut m = [[0.0f32; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    let mut add = 0.0;
    let daltonize = |no: &[[f32; 3]; 3], shift: &[[f32; 3]; 3]| {
        // What is not seen, moved to where it is: I + s * shift * (I - no).
        let mut out = [[0.0f32; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                let lost = |k: usize| f32::from(k == j) - no[k][j];
                let moved: f32 = (0..3).map(|k| shift[i][k] * lost(k)).sum();
                *v = f32::from(i == j) + s * moved;
            }
        }
        out
    };
    const FROM_RED: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.7, 1.0, 0.0], [0.7, 0.0, 1.0]];
    const FROM_GREEN: [[f32; 3]; 3] = [[1.0, 0.7, 0.0], [0.0, 0.0, 0.0], [0.0, 0.7, 1.0]];
    const FROM_BLUE: [[f32; 3]; 3] = [[1.0, 0.0, 0.7], [0.0, 1.0, 0.7], [0.0, 0.0, 0.0]];
    match f {
        Filter::Gray | Filter::GrayInverted => {
            let s = if f == Filter::Gray { s } else { 1.0 };
            for (i, row) in m.iter_mut().enumerate() {
                for (j, v) in row.iter_mut().enumerate() {
                    let luma = [0.2126, 0.7152, 0.0722][j];
                    *v = f32::from(i == j) * (1.0 - s) + luma * s;
                }
            }
        }
        Filter::Inverted => {}
        Filter::RedWeak => m = daltonize(&NO_RED, &FROM_RED),
        Filter::GreenWeak => m = daltonize(&NO_GREEN, &FROM_GREEN),
        Filter::BlueWeak => m = daltonize(&NO_BLUE, &FROM_BLUE),
    }
    if matches!(f, Filter::Inverted | Filter::GrayInverted) {
        m.iter_mut().flatten().for_each(|v| *v = -*v);
        add = 1.0;
    }
    let mut out = [0.0; 25];
    for i in 0..3 {
        for j in 0..3 {
            out[i * 5 + j] = m[j][i];
        }
        out[20 + i] = add;
    }
    out[18] = 1.0;
    out[24] = 1.0;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn through(m: &[f32; 25], c: [f32; 3]) -> [f32; 3] {
        let input = [c[0], c[1], c[2], 1.0, 1.0];
        std::array::from_fn(|j| (0..5).map(|i| input[i] * m[i * 5 + j]).sum())
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }

    #[test]
    fn grays_stay_gray_and_alpha_stays() {
        for (f, ..) in Filter::ALL {
            let m = colors(f, 1.0);
            for g in [0.0, 0.4, 1.0] {
                let out = through(&m, [g; 3]);
                let inverted = matches!(f, Filter::Inverted | Filter::GrayInverted);
                let want = if inverted { 1.0 - g } else { g };
                assert!(near(out, [want; 3]), "{f:?} {g} {out:?}");
            }
            assert_eq!((m[18], m[24], m[3], m[23]), (1.0, 1.0, 0.0, 0.0));
        }
    }

    #[test]
    fn filters_do_what_they_say() {
        let red = [1.0, 0.0, 0.0];
        assert!(near(
            through(&colors(Filter::Inverted, 1.0), red),
            [0.0, 1.0, 1.0]
        ));
        let g = through(&colors(Filter::Gray, 1.0), red);
        assert!(near(g, [0.2126; 3]));
        // Without strength: as it is.
        for f in [Filter::Gray, Filter::RedWeak, Filter::BlueWeak] {
            assert!(near(through(&colors(f, 0.0), red), red));
        }
        // Pure red looks dark without red cones: some of it goes into blue.
        assert!(through(&colors(Filter::RedWeak, 1.0), red)[2] > 0.3);
    }

    #[test]
    fn steps() {
        let m = Magnifier::default();
        assert_eq!(m.stepped(100, true), 200);
        assert_eq!(m.stepped(200, true), 300);
        assert_eq!(m.stepped(200, false), 100);
        assert_eq!(m.stepped(100, false), 100);
        assert_eq!(m.stepped(1600, true), 1600);
        let m = Magnifier { zoom: 350, ..m };
        assert_eq!(m.stepped(100, true), 350);
    }

    #[test]
    fn round_trip_and_nonsense() {
        let m = Magnifier {
            zoom: 450,
            lens: true,
            typing: false,
            filter_on: true,
            filter: Filter::BlueWeak,
            strength: 60,
            ..Default::default()
        };
        assert_eq!(Magnifier::parse(&m.to_text()), m);
        let odd = Magnifier::parse("zoom = 3\nfilter.kind = pink\nstep = many\nsmooth = maybe\n");
        assert_eq!(
            odd,
            Magnifier {
                zoom: 110,
                ..Default::default()
            }
        );
    }
}
