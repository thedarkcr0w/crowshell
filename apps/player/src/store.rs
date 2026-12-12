//! What the Player remembers: `%LOCALAPPDATA%\CrowShell\player\player.ini`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
    /// Subtitles are shown when a film has some.
    pub subtitles: bool,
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
            subtitles: true,
        }
    }
}

/// A number that is one ("NaN" would be heard).
fn number(s: &str) -> Option<f32> {
    s.parse().ok().filter(|n: &f32| n.is_finite())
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
                "volume" => s.volume = number(v).unwrap_or(s.volume).clamp(0.0, 1.0),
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
                        *g = number(v.trim()).unwrap_or(0.0).clamp(-12.0, 12.0);
                    }
                }
                "visual" => s.visual = v.parse().unwrap_or(0),
                "subtitles" => s.subtitles = v != "false",
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let gains: Vec<String> = self.gains.iter().map(|g| format!("{g:.1}")).collect();
        format!(
            "volume = {:.3}\nshuffle = {}\nrepeat = {}\nequalizer = {}\ngains = {}\nvisual = {}\nsubtitles = {}\n",
            self.volume,
            self.shuffle,
            match self.repeat {
                Repeat::Off => "off",
                Repeat::All => "all",
                Repeat::One => "one",
            },
            self.equalizer,
            gains.join(","),
            self.visual,
            self.subtitles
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
        if let Err(e) =
            crow_win32::saving::whole_with(&h.join("player.ini"), self.to_text().as_bytes())
        {
            eprintln!("settings not kept: {e}");
        }
    }
}

/// Where films (and long recordings) were left: `positions`, the last one first.
#[derive(Default)]
pub struct Positions {
    all: Vec<(PathBuf, f64)>,
}

impl Positions {
    /// So many are remembered.
    const MOST: usize = 200;

    pub fn parse(text: &str) -> Self {
        let line = |l: &str| {
            let (at, path) = l.split_once('\t')?;
            Some((PathBuf::from(path), at.parse().ok()?))
        };
        Self {
            all: text.lines().filter_map(line).collect(),
        }
    }

    fn to_text(&self) -> String {
        let line = |(p, at): &(PathBuf, f64)| format!("{at:.1}\t{}\n", p.display());
        self.all.iter().map(line).collect()
    }

    pub fn load() -> Self {
        library::home()
            .and_then(|h| std::fs::read_to_string(h.join("positions")).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(h) = library::home() else { return };
        let _ = std::fs::create_dir_all(&h);
        if let Err(e) =
            crow_win32::saving::whole_with(&h.join("positions"), self.to_text().as_bytes())
        {
            eprintln!("positions not kept: {e}");
        }
    }

    pub fn of(&self, path: &Path) -> Option<f64> {
        self.all.iter().find(|p| p.0 == path).map(|p| p.1)
    }

    /// It was left at a time. Near its beginning or end there is nothing to remember.
    pub fn keep(&mut self, path: &Path, at: f64, long: f64) {
        if self.note(path, at, long) {
            self.save();
        }
    }

    fn note(&mut self, path: &Path, at: f64, long: f64) -> bool {
        let n = self.all.len();
        self.all.retain(|p| p.0 != path);
        let matters = at > 30.0 && at < long * 0.95;
        if matters {
            self.all.insert(0, (path.to_path_buf(), at));
            self.all.truncate(Self::MOST);
        }
        matters || self.all.len() != n
    }
}

/// How often each song was heard, and when last (seconds since 1970): `plays`. A song is
/// heard when half of it was, or four minutes, as players have counted since Windows Media
/// Player.
#[derive(Default)]
pub struct Plays {
    all: HashMap<PathBuf, (u32, u64)>,
    /// The file is there but could not be read (another program had it, say): it is not
    /// written over with only what was heard since.
    unread: bool,
}

impl Plays {
    pub fn parse(text: &str) -> Self {
        let line = |l: &str| {
            let mut p = l.splitn(3, '\t');
            let (n, last, path) = (p.next()?, p.next()?, p.next()?);
            Some((PathBuf::from(path), (n.parse().ok()?, last.parse().ok()?)))
        };
        Self {
            all: text.lines().filter_map(line).collect(),
            unread: false,
        }
    }

    fn to_text(&self) -> String {
        let mut all: Vec<_> = self.all.iter().collect();
        all.sort();
        let line =
            |(p, (n, last)): (&PathBuf, &(u32, u64))| format!("{n}\t{last}\t{}\n", p.display());
        all.into_iter().map(line).collect()
    }

    pub fn load() -> Self {
        library::home()
            .map(|h| Self::load_from(&h.join("plays")))
            .unwrap_or_default()
    }

    /// A letter that is damaged loses its line, not the others.
    fn load_from(f: &Path) -> Self {
        match std::fs::read(f) {
            Ok(b) => Self::parse(&String::from_utf8_lossy(&b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                eprintln!("plays not read: {e}");
                Self {
                    unread: true,
                    ..Self::default()
                }
            }
        }
    }

    pub fn save(&self) {
        // Tests count, too, but not among the user's.
        let Some(h) = library::home().filter(|_| !cfg!(test)) else {
            return;
        };
        let _ = std::fs::create_dir_all(&h);
        self.save_to(&h.join("plays"));
    }

    fn save_to(&self, f: &Path) {
        if self.unread {
            return;
        }
        if let Err(e) = crow_win32::saving::whole_with(f, self.to_text().as_bytes()) {
            eprintln!("plays not kept: {e}");
        }
    }

    /// How often, and when last; (0, 0) for never.
    pub fn of(&self, path: &Path) -> (u32, u64) {
        self.all.get(path).copied().unwrap_or_default()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// It was heard (now: seconds since 1970). Kept by [`Plays::save`].
    pub fn heard(&mut self, path: &Path, now: u64) {
        let e = self.all.entry(path.to_path_buf()).or_default();
        *e = (e.0.saturating_add(1), now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Months of counts are not lost to a file that can't be read for a moment, nor to one
    /// damaged letter.
    #[test]
    fn counts_are_not_lost() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("crow-plays-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("plays");
        let mut b = b"7\t100\tC:\\a.mp3\n2\t50\tC:\\b\xC3".to_vec();
        b.extend(b"\n3\t60\tC:\\c.mp3\n");
        std::fs::write(&f, &b).unwrap();
        let p = Plays::load_from(&f);
        assert_eq!(p.of(Path::new(r"C:\a.mp3")), (7, 100));
        assert_eq!(p.of(Path::new(r"C:\c.mp3")), (3, 60));
        // Held by another program.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&f)
            .unwrap();
        let mut p = Plays::load_from(&f);
        drop(held);
        p.heard(Path::new(r"C:\new.mp3"), 200);
        p.save_to(&f);
        assert_eq!(std::fs::read(&f).unwrap(), b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn counts_what_was_heard() {
        let mut p = Plays::default();
        let (a, b) = (Path::new(r"C:\a\b c.mp3"), Path::new(r"C:\tab\x.flac"));
        p.heard(a, 100);
        p.heard(a, 250);
        p.heard(b, 200);
        let q = Plays::parse(&p.to_text());
        assert_eq!((q.of(a), q.of(b)), ((2, 250), (1, 200)));
        assert_eq!(q.of(Path::new("none")), (0, 0));
        assert!(Plays::parse("x\ty\tz\nnonsense\n").is_empty());
    }

    #[test]
    fn remembers_where_a_film_was_left() {
        let mut p = Positions::default();
        let (a, b) = (Path::new(r"C:\a b.mp4"), Path::new(r"C:\b.mkv"));
        assert!(!p.note(a, 10.0, 6000.0)); // just begun
        assert!(p.note(a, 1200.5, 6000.0));
        assert!(p.note(b, 60.0, 6000.0));
        let q = Positions::parse(&p.to_text());
        assert_eq!((q.of(a), q.of(b)), (Some(1200.5), Some(60.0)));
        assert!(p.note(a, 5990.0, 6000.0)); // seen to its end
        assert_eq!(p.of(a), None);
        assert_eq!(p.all.len(), 1);
    }

    #[test]
    fn round_trip() {
        let mut s = Store {
            volume: 0.25,
            shuffle: true,
            repeat: Repeat::One,
            equalizer: true,
            visual: 2,
            subtitles: false,
            ..Default::default()
        };
        s.gains[3] = -4.5;
        assert_eq!(Store::parse(&s.to_text()), s);
        assert_eq!(Store::parse("volume = loud\nx\n"), Store::default());
        let odd = "volume = NaN\ngains = nan,inf,-inf\n";
        assert_eq!(Store::parse(odd), Store::default());
    }
}
