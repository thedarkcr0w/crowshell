//! What the Player remembers: `%LOCALAPPDATA%\CrowShell\player\player.ini`.

use crate::equalizer::Gains;
use crate::library;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Store {
    /// 0 to 1.
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub equalizer: bool,
    pub gains: Gains,
    /// Which visualization.
    pub visual: usize,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            volume: 0.7,
            shuffle: false,
            repeat: Repeat::Off,
            equalizer: false,
            gains: [0.0; 10],
            visual: 0,
        }
    }
}

impl Store {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "volume" => s.volume = v.parse().unwrap_or(s.volume).clamp(0.0, 1.0),
                "shuffle" => s.shuffle = v == "true",
                "repeat" => {
                    s.repeat = match v {
                        "all" => Repeat::All,
                        "one" => Repeat::One,
                        _ => Repeat::Off,
                    }
                }
                "equalizer" => s.equalizer = v == "true",
                "gains" => {
                    for (g, v) in s.gains.iter_mut().zip(v.split(',')) {
                        *g = v.trim().parse().unwrap_or(0.0f32).clamp(-12.0, 12.0);
                    }
                }
                "visual" => s.visual = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let gains: Vec<String> = self.gains.iter().map(|g| format!("{g:.1}")).collect();
        format!(
            "volume = {:.3}\nshuffle = {}\nrepeat = {}\nequalizer = {}\ngains = {}\nvisual = {}\n",
            self.volume,
            self.shuffle,
            match self.repeat {
                Repeat::Off => "off",
                Repeat::All => "all",
                Repeat::One => "one",
            },
            self.equalizer,
            gains.join(","),
            self.visual
        )
    }

    pub fn load() -> Self {
        library::home()
            .and_then(|h| std::fs::read_to_string(h.join("player.ini")).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(h) = library::home() else { return };
        let _ = std::fs::create_dir_all(&h);
        if let Err(e) = std::fs::write(h.join("player.ini"), self.to_text()) {
            eprintln!("settings not kept: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut s = Store {
            volume: 0.25,
            shuffle: true,
            repeat: Repeat::One,
            equalizer: true,
            visual: 2,
            ..Default::default()
        };
        s.gains[3] = -4.5;
        assert_eq!(Store::parse(&s.to_text()), s);
        assert_eq!(Store::parse("volume = loud\nx\n"), Store::default());
    }
}
