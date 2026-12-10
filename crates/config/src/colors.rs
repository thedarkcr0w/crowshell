//! The color picker's settings and the colors picked: `%LOCALAPPDATA%\CrowShell\colors.ini`,
//! written by `crowshell-colors` and Settings.

use std::path::PathBuf;

use crate::parse_color;

/// How colors are written: the names, and the pattern each is (PowerToys' parameters, see
/// `crowshell-colors`).
/// <https://learn.microsoft.com/en-us/windows/powertoys/color-picker>
pub const FORMATS: [(&str, &str); 16] = [
    ("HEX", "#%ReX%GrX%BlX"),
    ("RGB", "rgb(%Re, %Gr, %Bl)"),
    ("HSL", "hsl(%Hu, %Sl%, %Ll%)"),
    ("HSV", "hsv(%Hu, %Sb%, %Va%)"),
    ("CMYK", "cmyk(%Cy%, %Ma%, %Ye%, %Bk%)"),
    ("HSB", "hsb(%Hu, %Sb%, %Br%)"),
    ("HSI", "hsi(%Hu, %Si%, %In%)"),
    ("HWB", "hwb(%Hu, %Wh%, %Bn%)"),
    ("NCol", "%Hn, %Wh%, %Bn%"),
    ("CIELAB", "CIELab(%Lc, %Ca, %Cb)"),
    ("CIEXYZ", "XYZ(%Xv, %Yv, %Zv)"),
    ("Oklab", "oklab(%Lo, %Oa, %Ob)"),
    ("Oklch", "oklch(%Lo, %Oc, %Oh)"),
    ("VEC4", "(%Reff, %Grff, %Blff, 1f)"),
    ("Decimal", "%Dv"),
    ("HEX Int", "0xFF%ReX%GrX%BlX"),
];

/// Colors kept at most.
pub const MOST: usize = 60;
/// Formats of the user's own at most.
pub const OWN: usize = 12;

/// What a click on the screen does, besides copying the color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Click {
    /// The editor opens.
    #[default]
    Editor,
    Close,
    /// Picking goes on.
    Stay,
}

impl Click {
    pub const ALL: [(Self, &'static str, &'static str); 3] = [
        (Self::Editor, "editor", "Copy and open the editor"),
        (Self::Close, "close", "Only copy"),
        (Self::Stay, "stay", "Copy and keep picking"),
    ];
}

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors {
    /// The name of one of [`FORMATS`] or of `own`.
    pub format: String,
    pub click: Click,
    /// Names and patterns of the user's own.
    pub own: Vec<(String, String)>,
    /// The colors picked, newest first.
    pub picked: Vec<Rgb>,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            format: FORMATS[0].0.into(),
            click: Click::default(),
            own: Vec::new(),
            picked: Vec::new(),
        }
    }
}

impl Colors {
    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("colors.ini"))
    }

    /// Reads `key = value` lines; what is missing or wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "format" => s.format = v.into(),
                "click" => {
                    if let Some(c) = Click::ALL.iter().find(|c| c.1 == v) {
                        s.click = c.0;
                    }
                }
                "own" => {
                    if let Some((name, pattern)) = v.split_once('|')
                        && s.own.len() < OWN
                    {
                        let one = (name.trim().to_string(), pattern.trim().to_string());
                        s.own.push(one);
                    }
                }
                "color" => {
                    if let Some(c) = parse_color(v)
                        && s.picked.len() < MOST
                        && !s.picked.contains(&c)
                    {
                        s.picked.push(c);
                    }
                }
                _ => {}
            }
        }
        if s.pattern_of(&s.format).is_none() {
            s.format = FORMATS[0].0.into();
        }
        s
    }

    pub fn to_text(&self) -> String {
        let click = Click::ALL.iter().find(|c| c.0 == self.click);
        let click = click.map_or("editor", |c| c.1);
        let mut out = format!("format = {}\nclick = {click}\n", self.format);
        for (name, pattern) in &self.own {
            out.push_str(&format!("own = {name} | {pattern}\n"));
        }
        for (r, g, b) in &self.picked {
            out.push_str(&format!("color = #{r:02X}{g:02X}{b:02X}\n"));
        }
        out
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

    /// All formats: names and patterns.
    pub fn formats(&self) -> impl Iterator<Item = (&str, &str)> {
        let own = self.own.iter().map(|(n, p)| (n.as_str(), p.as_str()));
        FORMATS.into_iter().chain(own)
    }

    pub fn pattern_of(&self, name: &str) -> Option<&str> {
        self.formats().find(|f| f.0 == name).map(|f| f.1)
    }

    /// The pattern a click copies a color by.
    pub fn pattern(&self) -> &str {
        self.pattern_of(&self.format).unwrap_or(FORMATS[0].1)
    }

    /// Puts a color before the others.
    pub fn add(&mut self, c: Rgb) {
        self.picked.retain(|p| *p != c);
        self.picked.insert(0, c);
        self.picked.truncate(MOST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip() {
        let mut s = Colors::default();
        assert_eq!(Colors::parse(&s.to_text()), s);
        s.own.push(("Mine".into(), "0x%BlX = %Na".into()));
        s.format = "Mine".into();
        s.click = Click::Stay;
        s.add((1, 2, 3));
        s.add((255, 0, 10));
        s.add((1, 2, 3));
        assert_eq!(s.picked, [(1, 2, 3), (255, 0, 10)]);
        assert_eq!(s.pattern(), "0x%BlX = %Na");
        assert_eq!(Colors::parse(&s.to_text()), s);
        let bad = Colors::parse("format = Nope\ncolor = red\nclick = x\n");
        assert_eq!(bad, Colors::default());
        for i in 0..200u8 {
            s.add((i, 0, 0));
        }
        assert_eq!(s.picked.len(), MOST);
    }
}
