//! What Video keeps between its windows, in `%LOCALAPPDATA%\CrowShell\video\`: its settings
//! (`settings.ini`), where each film was left off (`positions`), the files opened lately
//! (`recent`). Each is written whole (`crow_win32::saving`); what can't be read is as usual.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::engine::Deinterlace;

/// The folder (`CROWSHELL_VIDEO_DIR` for checks).
pub fn folder() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("CROWSHELL_VIDEO_DIR") {
        return Some(PathBuf::from(d));
    }
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("video"))
}

fn write(name: &str, text: &str) {
    let Some(dir) = folder() else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Err(e) = crow_win32::saving::whole_with(&dir.join(name), text.as_bytes()) {
        eprintln!("{name}: {e}");
    }
}

fn read(name: &str) -> String {
    folder()
        .and_then(|d| std::fs::read_to_string(d.join(name)).ok())
        .unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// 0 to 2 (200 %).
    pub volume: f32,
    pub muted: bool,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub hardware: bool,
    pub deinterlace: Deinterlace,
    /// Elapsed or what is left, under the seek bar.
    pub remaining: bool,
    pub on_top: bool,
    /// Subtitles' size: 1 is a twentieth of the picture's height.
    pub subtitle_size: f32,
    pub equalizer: Option<[f32; 10]>,
    pub normalize: bool,
    /// Where a film was left off, asked when it is opened again.
    pub resume: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
            repeat: Repeat::Off,
            shuffle: false,
            hardware: true,
            deinterlace: Deinterlace::Auto,
            remaining: false,
            on_top: false,
            subtitle_size: 1.0,
            equalizer: None,
            normalize: false,
            resume: true,
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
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
                "volume" => {
                    s.volume = v
                        .parse()
                        .ok()
                        .filter(|x: &f32| (0.0..=2.0).contains(x))
                        .unwrap_or(s.volume);
                }
                "muted" => s.muted = flag(s.muted),
                "repeat" => {
                    s.repeat = match v {
                        "all" => Repeat::All,
                        "one" => Repeat::One,
                        _ => Repeat::Off,
                    }
                }
                "shuffle" => s.shuffle = flag(s.shuffle),
                "hardware" => s.hardware = flag(s.hardware),
                "deinterlace" => {
                    s.deinterlace = match v {
                        "on" => Deinterlace::On,
                        "off" => Deinterlace::Off,
                        _ => Deinterlace::Auto,
                    }
                }
                "remaining" => s.remaining = flag(s.remaining),
                "on_top" => s.on_top = flag(s.on_top),
                "subtitles.size" => {
                    s.subtitle_size = v
                        .parse()
                        .ok()
                        .filter(|x: &f32| (0.4..=3.0).contains(x))
                        .unwrap_or(s.subtitle_size);
                }
                "equalizer" => {
                    let g: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if let Ok(g) = <[f32; 10]>::try_from(g.as_slice()) {
                        s.equalizer = Some(g.map(|x| x.clamp(-20.0, 20.0)));
                    }
                }
                "normalize" => s.normalize = flag(s.normalize),
                "resume" => s.resume = flag(s.resume),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let repeat = match self.repeat {
            Repeat::Off => "off",
            Repeat::All => "all",
            Repeat::One => "one",
        };
        let deint = match self.deinterlace {
            Deinterlace::Auto => "auto",
            Deinterlace::On => "on",
            Deinterlace::Off => "off",
        };
        let mut t = format!(
            "volume = {:.2}\nmuted = {}\nrepeat = {repeat}\nshuffle = {}\nhardware = {}\n\
             deinterlace = {deint}\nremaining = {}\non_top = {}\nsubtitles.size = {:.2}\n\
             normalize = {}\nresume = {}\n",
            self.volume,
            self.muted,
            self.shuffle,
            self.hardware,
            self.remaining,
            self.on_top,
            self.subtitle_size,
            self.normalize,
            self.resume
        );
        if let Some(g) = &self.equalizer {
            let g: Vec<String> = g.iter().map(|x| format!("{x:.1}")).collect();
            t.push_str(&format!("equalizer = {}\n", g.join(",")));
        }
        t
    }

    pub fn load() -> Self {
        Self::parse(&read("settings.ini"))
    }

    pub fn save(&self) {
        write("settings.ini", &self.to_text());
    }
}

/// Where films were left off: a line each, newest last, at most [`Positions::MOST`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Positions {
    /// The file, seconds into it, its length, when.
    pub all: Vec<(String, f64, f64, u64)>,
}

impl Positions {
    pub const MOST: usize = 300;

    pub fn parse(text: &str) -> Self {
        let all = text
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(4, '\t');
                let at = p.next()?.parse().ok()?;
                let long = p.next()?.parse().ok()?;
                let when = p.next()?.parse().ok()?;
                let file = p.next()?.to_string();
                Some((file, at, long, when))
            })
            .collect();
        Self { all }
    }

    pub fn to_text(&self) -> String {
        self.all
            .iter()
            .map(|(f, at, long, when)| format!("{at:.1}\t{long:.1}\t{when}\t{f}\n"))
            .collect()
    }

    pub fn load() -> Self {
        Self::parse(&read("positions"))
    }

    pub fn save(&self) {
        write("positions", &self.to_text());
    }

    fn key(file: &str) -> String {
        file.to_lowercase()
    }

    /// Where to ask to continue a film from: not its first or last seconds.
    pub fn of(&self, file: &str) -> Option<f64> {
        let k = Self::key(file);
        let (_, at, long, _) = self.all.iter().rev().find(|e| Self::key(&e.0) == k)?;
        (*at > 10.0 && (*long <= 0.0 || *at < long - 15.0)).then_some(*at)
    }

    /// Notes where a film is; a film watched to its end (or barely begun) is forgotten.
    pub fn note(&mut self, file: &str, at: f64, long: f64) {
        let k = Self::key(file);
        self.all.retain(|e| Self::key(&e.0) != k);
        if at > 10.0 && (long <= 0.0 || at < long - 15.0) {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            self.all.push((file.to_string(), at, long, now));
        }
        let over = self.all.len().saturating_sub(Self::MOST);
        self.all.drain(..over);
    }
}

/// The files opened lately, newest first.
pub fn recent() -> Vec<String> {
    read("recent")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

pub fn add_recent(file: &str) {
    let mut all = recent();
    all.retain(|f| !f.eq_ignore_ascii_case(file));
    all.insert(0, file.to_string());
    all.truncate(20);
    write("recent", &all.join("\n"));
}

pub fn clear_recent() {
    write("recent", "");
}

/// Leaves files for the Video that is open already (a second start).
pub fn leave(files: &[String]) -> std::io::Result<()> {
    let dir = folder().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("open-{}.txt", std::process::id()));
    crow_win32::saving::whole_with(&file, files.join("\n").as_bytes())
}

/// The files others left.
pub fn left() -> Vec<String> {
    let Some(dir) = folder() else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("open-") && name.ends_with(".txt") {
            let s = std::fs::read_to_string(e.path()).unwrap_or_default();
            v.extend(s.lines().filter(|l| !l.is_empty()).map(str::to_string));
            let _ = std::fs::remove_file(e.path());
        }
    }
    v
}

/// Where snapshots go: Pictures\Video snapshots.
pub fn snapshots() -> Option<PathBuf> {
    let pictures = crow_win32::files::known_folder(crow_win32::files::Known::Pictures)?;
    Some(Path::new(&pictures).join("Video snapshots"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back() {
        let s = Settings {
            volume: 1.5,
            repeat: Repeat::One,
            deinterlace: Deinterlace::Off,
            equalizer: Some([1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, -2.0]),
            subtitle_size: 1.5,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(
            Settings::parse("volume = 9\nrepeat = x"),
            Settings::default()
        );
    }

    #[test]
    fn positions_are_kept_for_films_not_done() {
        let mut p = Positions::default();
        p.note(r"C:\a.mkv", 754.0, 6000.0);
        p.note(r"C:\b.mkv", 5.0, 6000.0);
        p.note(r"C:\c.mkv", 5990.0, 6000.0);
        assert_eq!(p.of(r"c:\A.mkv"), Some(754.0));
        assert_eq!(p.of(r"C:\b.mkv"), None);
        assert_eq!(p.of(r"C:\c.mkv"), None);
        let again = Positions::parse(&p.to_text());
        assert_eq!(again.of(r"C:\a.mkv"), Some(754.0));
        p.note(r"C:\a.mkv", 5999.0, 6000.0);
        assert_eq!(p.of(r"C:\a.mkv"), None);
        for i in 0..400 {
            p.note(&format!(r"C:\{i}.mkv"), 100.0, 0.0);
        }
        assert_eq!(p.all.len(), Positions::MOST);
    }
}
