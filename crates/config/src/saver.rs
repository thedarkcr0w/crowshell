//! How CrowShell's screen savers look: `%LOCALAPPDATA%\CrowShell\saver.ini`, written by
//! Settings and read by `crowshell-saver`.

use std::path::PathBuf;

/// The screen savers: what the file calls them, and people.
pub const STYLES: [(&str, &str); 9] = [
    ("aurora", "Aurora"),
    ("bubbles", "Bubbles"),
    ("ribbons", "Ribbons"),
    ("pipes", "Pipes"),
    ("starfield", "Starfield"),
    ("text", "3D Text"),
    ("mystify", "Mystify"),
    ("photos", "Photos"),
    ("blank", "Blank"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saver {
    /// One of [`STYLES`].
    pub style: String,
    /// How fast, and how many (bubbles, ribbons, stars): 0 to 100, 50 is usual.
    pub speed: u8,
    pub amount: u8,
    /// Bubbles float over the desktop; otherwise in the dark.
    pub desktop: bool,
    /// 3D text: the time, or these words.
    pub clock: bool,
    pub text: String,
    /// Photos: the folder; empty: the user's Pictures.
    pub folder: String,
    pub photo_seconds: u32,
    pub shuffle: bool,
    /// Frames each second, at most.
    pub frames: u32,
}

impl Default for Saver {
    fn default() -> Self {
        Self {
            style: "aurora".into(),
            speed: 50,
            amount: 50,
            desktop: true,
            clock: true,
            text: "CrowShell".into(),
            folder: String::new(),
            photo_seconds: 8,
            shuffle: true,
            frames: 60,
        }
    }
}

impl Saver {
    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("saver.ini"))
    }

    /// Reads `key = value` lines; what is missing or wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            let number = |max: u32| v.parse::<u32>().ok().filter(|n| *n <= max);
            let on = || v == "true";
            match k.trim() {
                "style" if STYLES.iter().any(|(id, _)| *id == v) => s.style = v.into(),
                "speed" => s.speed = number(100).map_or(s.speed, |n| n as u8),
                "amount" => s.amount = number(100).map_or(s.amount, |n| n as u8),
                "desktop" => s.desktop = on(),
                "clock" => s.clock = on(),
                "text" if !v.is_empty() => s.text = v.chars().take(40).collect(),
                "folder" => s.folder = v.into(),
                "photo_seconds" => {
                    s.photo_seconds = number(3600).map_or(s.photo_seconds, |n| n.max(3));
                }
                "shuffle" => s.shuffle = on(),
                "frames" => s.frames = number(480).map_or(s.frames, |n| n.max(10)),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        format!(
            "style = {}\nspeed = {}\namount = {}\ndesktop = {}\nclock = {}\ntext = {}\n\
             folder = {}\nphoto_seconds = {}\nshuffle = {}\nframes = {}\n",
            self.style,
            self.speed,
            self.amount,
            self.desktop,
            self.clock,
            self.text,
            self.folder,
            self.photo_seconds,
            self.shuffle,
            self.frames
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_nonsense() {
        let s = Saver {
            style: "pipes".into(),
            text: "Hello = you".into(),
            clock: false,
            folder: r"D:\My pictures".into(),
            ..Default::default()
        };
        assert_eq!(Saver::parse(&s.to_text()), s);
        let odd = Saver::parse("style = nothing\nspeed = 900\nframes = 1\nphoto_seconds = 0\n");
        assert_eq!((odd.style.as_str(), odd.speed), ("aurora", 50));
        assert_eq!((odd.frames, odd.photo_seconds), (10, 3));
    }
}
