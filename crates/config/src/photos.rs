//! What Photos keeps between its windows: `%LOCALAPPDATA%\CrowShell\photos.ini`, written by
//! `crowshell-photos`.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photos {
    /// The folder's films are shown among its pictures, as Windows 10 and 11's Photos has them
    /// (off: Windows Photo Viewer showed none).
    pub films: bool,
    /// The slideshow: slow (0), medium (1) or fast (2); shuffled; from the start again after
    /// the last.
    pub slide_speed: u8,
    pub shuffle: bool,
    pub looping: bool,
}

impl Default for Photos {
    fn default() -> Self {
        Self {
            films: false,
            slide_speed: 1,
            shuffle: false,
            looping: true,
        }
    }
}

impl Photos {
    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("photos.ini"))
    }

    /// Reads `key = value` lines; what is missing or wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut p = Self::default();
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
            match k.trim() {
                "films" => p.films = flag(p.films),
                "slides.speed" => {
                    p.slide_speed = v.parse().ok().filter(|&s| s <= 2).unwrap_or(p.slide_speed);
                }
                "slides.shuffle" => p.shuffle = flag(p.shuffle),
                "slides.loop" => p.looping = flag(p.looping),
                _ => {}
            }
        }
        p
    }

    pub fn to_text(&self) -> String {
        format!(
            "films = {}\nslides.speed = {}\nslides.shuffle = {}\nslides.loop = {}\n",
            self.films, self.slide_speed, self.shuffle, self.looping
        )
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| crate::file::load(&p))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        crate::file::save(&p, &self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes_and_survives_the_rest() {
        let p = Photos {
            films: true,
            slide_speed: 2,
            shuffle: true,
            looping: false,
        };
        assert_eq!(Photos::parse(&p.to_text()), p);
        let bad = "films = yes\nslides.speed = 7\n\u{FEFF}slides.loop\n=\nslides.shuffle = true";
        let read = Photos::parse(bad);
        assert_eq!(
            read,
            Photos {
                shuffle: true,
                ..Default::default()
            }
        );
        assert_eq!(Photos::parse(""), Photos::default());
    }
}
