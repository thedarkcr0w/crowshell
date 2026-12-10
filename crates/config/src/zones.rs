//! The places for windows that the user drew on a display (Settings > Multitasking): a window
//! that is dragged with Shift goes into one. Kept in `%LOCALAPPDATA%\CrowShell\zones.ini`, a
//! line for each display: its name, and its places in hundredths of a percent of it.

use std::path::PathBuf;

/// All of a display's width or height.
pub const WHOLE: u16 = 10_000;
/// The least a place may be wide or high.
pub const LEAST: u16 = 500;
/// How many there may be on a display.
pub const MOST: usize = 16;

/// A place: how far from the left and the top, and how wide and high, of [`WHOLE`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Place {
    /// `None` where it is too small or not all on the display.
    pub fn new(x: u16, y: u16, w: u16, h: u16) -> Option<Self> {
        let fits = |at: u16, size: u16| size >= LEAST && at <= WHOLE && size <= WHOLE - at;
        (fits(x, w) && fits(y, h)).then_some(Self { x, y, w, h })
    }

    /// The place between two corners, in any order, at the nearest lines of a grid.
    pub fn between(a: (f32, f32), b: (f32, f32), grid: (u16, u16)) -> Option<Self> {
        let line = |v: f32, n: u16| {
            let i = (v.clamp(0.0, 1.0) * f32::from(n)).round() as u32;
            (i * u32::from(WHOLE) / u32::from(n)) as u16
        };
        let span = |a: f32, b: f32, n: u16| {
            let (a, b) = (line(a.min(b), n), line(a.max(b), n));
            (a, b - a)
        };
        let ((x, w), (y, h)) = (span(a.0, b.0, grid.0), span(a.1, b.1, grid.1));
        Self::new(x, y, w, h)
    }

    /// Whether a point of the display (0 to 1) is in it.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let whole = f32::from(WHOLE);
        let (x, y) = (x * whole, y * whole);
        x >= f32::from(self.x)
            && x < f32::from(self.x) + f32::from(self.w)
            && y >= f32::from(self.y)
            && y < f32::from(self.y) + f32::from(self.h)
    }

    fn parse(s: &str) -> Option<Self> {
        let n: Vec<u16> = s
            .split(',')
            .map(|v| v.trim().parse().ok())
            .collect::<Option<_>>()?;
        let [x, y, w, h] = n[..] else { return None };
        Self::new(x, y, w, h)
    }
}

/// The places of every display that has some.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Zones(Vec<(String, Vec<Place>)>);

impl Zones {
    pub fn of(&self, display: &str) -> &[Place] {
        self.0
            .iter()
            .find(|(n, _)| n == display)
            .map_or(&[], |(_, p)| p)
    }

    pub fn set(&mut self, display: &str, mut places: Vec<Place>) {
        self.0.retain(|(n, _)| n != display);
        places.truncate(MOST);
        if !places.is_empty() {
            self.0.push((display.to_string(), places));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What doesn't make sense is left out.
    pub fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if let Some((name, places)) = line.rsplit_once('=') {
                let places = places.split(';').filter_map(Place::parse).collect();
                all.set(name.trim(), places);
            }
        }
        all
    }

    pub fn to_text(&self) -> String {
        let mut out =
            String::from("# Places for windows on each display: x, y, width, height of 10000.\n");
        for (name, places) in &self.0 {
            let each: Vec<String> = places
                .iter()
                .map(|p| format!("{},{},{},{}", p.x, p.y, p.w, p.h))
                .collect();
            out.push_str(&format!("{name} = {}\n", each.join("; ")));
        }
        out
    }

    fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("zones.ini"))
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
        let tmp = p.with_extension("ini.tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, &p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_kept() {
        let mut z = Zones::default();
        z.set(
            "DEL#5&1",
            vec![
                Place::new(0, 0, 2500, 10000).unwrap(),
                Place::new(2500, 0, 7500, 5000).unwrap(),
            ],
        );
        z.set("ACI#2", vec![Place::new(0, 0, 10000, 5000).unwrap()]);
        assert_eq!(Zones::parse(&z.to_text()), z);
        assert_eq!(z.of("DEL#5&1").len(), 2);
        z.set("ACI#2", Vec::new());
        assert!(z.of("ACI#2").is_empty() && !z.is_empty());
        // Off the display, too small, nonsense.
        let z = Zones::parse("a = 5000,0,6000,10000; 0,0,10,10; x; 0,0,5000,5000\nb = \n");
        assert_eq!(z.of("a").len(), 1);
        assert!(z.of("b").is_empty());
    }

    #[test]
    fn drawn_places_are_on_the_grid() {
        let p = Place::between((0.52, 0.98), (0.01, 0.02), (24, 12)).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h), (0, 0, 5000, 10000));
        assert!(p.contains(0.49, 0.5) && !p.contains(0.51, 0.5));
        assert!(Place::between((0.5, 0.5), (0.51, 0.51), (24, 12)).is_none());
        assert!(Place::between((0.9, -1.0), (3.0, 2.0), (24, 12)).is_some());
    }
}
