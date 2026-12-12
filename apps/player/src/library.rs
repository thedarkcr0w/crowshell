//! The library: the songs and films in the user's folders, with what they say about
//! themselves. What was read once is kept in `%LOCALAPPDATA%\CrowShell\player\library`, so
//! only new and changed files are read again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crow_win32::files::{Known, known_folder};
use crow_win32::tags;

const SONGS: [&str; 10] = [
    "mp3", "m4a", "aac", "flac", "wma", "wav", "ogg", "oga", "opus", "mka",
];
const FILMS: [&str; 12] = [
    "mp4", "m4v", "mkv", "avi", "wmv", "mov", "webm", "mpg", "mpeg", "m2ts", "3gp", "asf",
];

/// The same, to choose files from.
pub const PATTERNS: &str = "*.mp3;*.m4a;*.aac;*.flac;*.wma;*.wav;*.ogg;*.opus;*.mka;*.m3u;*.m3u8;*.wpl;*.pls;\
     *.mp4;*.m4v;*.mkv;*.avi;*.wmv;*.mov;*.webm;*.mpg;*.mpeg;*.m2ts;*.3gp;*.asf";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    /// Whose the album is, where that is said.
    pub album_artist: String,
    pub album: String,
    pub genre: String,
    pub track: u32,
    pub disc: u32,
    pub year: u32,
    pub seconds: f64,
    /// Windows' stars: 0 for none, else 1 to 99 ([`stars`]).
    pub rating: u32,
    /// When the file came to this PC (made there), in seconds since 1970.
    pub added: u64,
    /// The file's size, and when it was written: what is known holds for that.
    pub stamp: (u64, u64),
}

impl Song {
    pub fn film(&self) -> bool {
        film(&self.path)
    }

    /// Whom to list it under.
    pub fn by(&self) -> &str {
        match (self.album_artist.as_str(), self.artist.as_str()) {
            ("", "") => "Unknown artist",
            ("", a) | (a, _) => a,
        }
    }

    /// A song that nothing is known of but its file.
    pub fn plain(path: &Path) -> Self {
        Self {
            title: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: path.to_path_buf(),
            ..Default::default()
        }
    }

    /// Reads what a file says about itself.
    pub fn read(path: &Path) -> Self {
        let mut s = Self::plain(path);
        if let Some(t) = tags::read(path) {
            if !t.title.is_empty() {
                s.title = t.title;
            }
            s.artist = t.artist;
            s.album_artist = t.album_artist;
            s.album = t.album;
            s.genre = t.genre;
            (s.track, s.disc, s.year, s.seconds) = (t.track, t.disc, t.year, t.seconds);
            s.rating = t.rating;
        }
        s
    }

    fn line(&self) -> String {
        let clean = |t: &str| t.replace(['\t', '\n', '\r'], " ");
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            self.path.display(),
            self.stamp.0,
            self.stamp.1,
            clean(&self.title),
            clean(&self.artist),
            clean(&self.album_artist),
            clean(&self.album),
            clean(&self.genre),
            self.track,
            self.disc,
            self.year,
            self.seconds,
            self.rating,
            self.added
        )
    }

    fn of_line(line: &str) -> Option<Self> {
        let mut p: Vec<&str> = line.split('\t').collect();
        // Lines of before stars were known: read again.
        let old = p.len() == 12;
        if old {
            p.extend(["0", "0"]);
        }
        let [
            path,
            size,
            time,
            title,
            artist,
            by,
            album,
            genre,
            track,
            disc,
            year,
            seconds,
            rating,
            added,
        ] = p.try_into().ok()?;
        let stamp = (size.parse().ok()?, time.parse().ok()?);
        Some(Self {
            path: path.into(),
            stamp: if old { (0, 0) } else { stamp },
            title: title.into(),
            artist: artist.into(),
            album_artist: by.into(),
            album: album.into(),
            genre: genre.into(),
            track: track.parse().ok()?,
            disc: disc.parse().ok()?,
            year: year.parse().ok()?,
            seconds: seconds.parse().ok()?,
            rating: rating.parse::<u32>().ok()?.min(99),
            added: added.parse().ok()?,
        })
    }
}

/// How many stars Windows shows for a rating (0 to 5).
/// <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-rating>
pub fn stars(rating: u32) -> u32 {
    match rating {
        0 => 0,
        1..=12 => 1,
        13..=37 => 2,
        38..=62 => 3,
        63..=87 => 4,
        _ => 5,
    }
}

/// The rating Windows writes for so many stars.
pub fn rating(stars: u32) -> u32 {
    match stars {
        0 => 0,
        1 => 1,
        n => (n.min(5) - 1) * 25 - u32::from(n >= 5),
    }
}

fn extension(path: &Path) -> String {
    let e = path.extension().unwrap_or_default();
    e.to_string_lossy().to_lowercase()
}

pub fn film(path: &Path) -> bool {
    FILMS.contains(&extension(path).as_str())
}

/// Whether it can be played, as far as its name says.
pub fn playable(path: &Path) -> bool {
    SONGS.contains(&extension(path).as_str()) || film(path)
}

/// Where CrowShell's Player keeps things.
pub fn home() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join("player"))
}

pub fn music() -> Option<PathBuf> {
    known_folder(Known::Music).map(PathBuf::from)
}

/// The files in folders and the folders in them that can be played.
pub fn files_in(folders: &[PathBuf]) -> Vec<PathBuf> {
    const DEEP: u32 = 12;
    let mut out = Vec::new();
    let mut dirs: Vec<(PathBuf, u32)> = folders.iter().map(|f| (f.clone(), 0)).collect();
    while let Some((dir, deep)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            let name = e.file_name();
            let name = name.to_string_lossy();
            // What programmers keep is not for listening.
            let odd = name.starts_with('.') || name == "node_modules";
            if t.is_dir() && deep < DEEP && !odd {
                dirs.push((p, deep + 1));
            } else if t.is_file() && playable(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// What the library is made of: all there is to play in the Music folder, and the films in
/// the Videos folder, where other sounds are not music.
pub fn files() -> Vec<PathBuf> {
    let mut out = files_in(&Vec::from_iter(music()));
    let videos = known_folder(Known::Videos).map(PathBuf::from);
    let films = files_in(&Vec::from_iter(videos));
    out.extend(films.into_iter().filter(|f| film(f)));
    out.sort();
    out.dedup();
    out
}

/// What was known the last time.
pub fn kept() -> Vec<Song> {
    home()
        .and_then(|h| std::fs::read_to_string(h.join("library")).ok())
        .map(|t| t.lines().filter_map(Song::of_line).collect())
        .unwrap_or_default()
}

/// Looks through the folders again; `None` when nothing changed. Takes a while the first
/// time: worker threads with COM only.
pub fn look(files: Vec<PathBuf>, known: &[Song]) -> Option<Vec<Song>> {
    let old: HashMap<&Path, &Song> = known.iter().map(|s| (s.path.as_path(), s)).collect();
    let mut changed = false;
    let mut out = Vec::new();
    for path in files {
        let meta = std::fs::metadata(&path).ok();
        let secs = |t: std::io::Result<std::time::SystemTime>| {
            let t = t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            t.map_or(0, |t| t.as_secs())
        };
        let stamp = meta
            .as_ref()
            .map_or((0, 0), |m| (m.len(), secs(m.modified())));
        // What was copied here is made here then; what was moved keeps its time.
        let added = meta.as_ref().map_or(0, |m| secs(m.created()));
        match old.get(path.as_path()) {
            Some(s) if s.stamp == stamp && s.added == added => out.push((*s).clone()),
            Some(s) if s.stamp == stamp => {
                changed = true;
                out.push(Song {
                    added,
                    ..(*s).clone()
                });
            }
            _ => {
                changed = true;
                // A film's name says enough, and reading one takes longer.
                let song = match film(&path) {
                    true => Song::plain(&path),
                    false => Song::read(&path),
                };
                out.push(Song {
                    stamp,
                    added,
                    ..song
                });
            }
        }
    }
    if !changed && out.len() == known.len() {
        return None;
    }
    if let Some(h) = home() {
        let _ = std::fs::create_dir_all(&h);
        let text: String = out.iter().map(Song::line).collect();
        if let Err(e) = std::fs::write(h.join("library"), text) {
            eprintln!("library not kept: {e}");
        }
    }
    Some(out)
}

/// The order songs of an album have.
pub fn in_album(a: &Song, b: &Song) -> std::cmp::Ordering {
    (a.disc, a.track, &a.title).cmp(&(b.disc, b.track, &b.title))
}

// --- Lists of songs --------------------------------------------------------------------------

/// Where lists of songs are kept.
pub fn lists_folder() -> Option<PathBuf> {
    // Tests make lists, too, but not among the user's.
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("crow-lists-{}", std::process::id())));
    }
    music().map(|m| m.join("Playlists"))
}

pub fn lists() -> Vec<PathBuf> {
    let dir = lists_folder().and_then(|d| std::fs::read_dir(d).ok());
    let mut out: Vec<PathBuf> = dir
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_list(p))
        .collect();
    out.sort();
    out
}

/// A playlist: ours, Windows Media Player's, or Winamp's.
pub fn is_list(file: &Path) -> bool {
    ["m3u", "m3u8", "wpl", "pls"].contains(&extension(file).as_str())
}

/// The files Windows Media Player's list names: `<media src="..\a &amp; b.mp3"/>`.
fn named_in_wpl(text: &str) -> Vec<String> {
    let media = text.split("<media").skip(1);
    media
        .filter_map(|m| {
            let m = &m[..m.find('>')?];
            let m = m[m.find("src")? + 3..].trim_start().strip_prefix('=')?;
            let m = m.trim_start();
            let quote = m.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let m = &m[1..];
            Some(&m[..m.find(quote)?])
        })
        .map(|s| {
            let s = s.replace("&lt;", "<").replace("&gt;", ">");
            let s = s.replace("&quot;", "\"").replace("&apos;", "'");
            s.replace("&#39;", "'").replace("&amp;", "&")
        })
        .collect()
}

/// The files Winamp's list names: `File1=a.mp3`.
fn named_in_pls(text: &str) -> Vec<String> {
    let line = |l: &str| {
        let (k, v) = l.split_once('=')?;
        let k = k.trim().to_lowercase();
        let n = k.strip_prefix("file")?;
        n.parse::<u32>().ok().map(|n| (n, v.trim().to_string()))
    };
    let mut all: Vec<(u32, String)> = text.lines().filter_map(line).collect();
    all.sort_by_key(|f| f.0);
    all.into_iter().map(|f| f.1).collect()
}

/// The files a list names.
pub fn read_list(file: &Path) -> Vec<PathBuf> {
    let Ok(bytes) = std::fs::read(file) else {
        return Vec::new();
    };
    // Older programs write the names as Windows' code page has them.
    let text = crate::subtitles::text_of(&bytes);
    let dir = file.parent().unwrap_or(Path::new(""));
    let names = match extension(file).as_str() {
        "wpl" => named_in_wpl(&text),
        "pls" => named_in_pls(&text),
        _ => text
            .trim_start_matches('\u{FEFF}')
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(String::from)
            .collect(),
    };
    names
        .into_iter()
        .map(|l| dir.join(l.replace('/', "\\")))
        .collect()
}

/// The file of a list of that name, whether there is one or not.
pub fn list_file(name: &str) -> Option<PathBuf> {
    let plain: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c => c,
        })
        .collect();
    Some(lists_folder()?.join(format!("{plain}.m3u8")))
}

pub fn write_list(name: &str, songs: &[PathBuf]) -> std::io::Result<PathBuf> {
    let f = list_file(name).ok_or_else(|| std::io::Error::other("there is no Music folder"))?;
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = String::from("#EXTM3U\n");
    for s in songs {
        text.push_str(&s.to_string_lossy());
        text.push('\n');
    }
    crow_win32::saving::over_with(&f, text.as_bytes())?;
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_as_windows_has_them() {
        let all: Vec<u32> = (0..=5).map(rating).collect();
        assert_eq!(all, [0, 1, 25, 50, 75, 99]);
        for n in 0..=5 {
            assert_eq!(stars(rating(n)), n);
        }
        assert_eq!(
            [stars(12), stars(13), stars(62), stars(63), stars(88)],
            [1, 2, 3, 4, 5]
        );
        assert_eq!(stars(255), 5);
    }

    #[test]
    fn lists_of_other_programs() {
        let wpl = r#"<?wpl version="1.0"?><smil><body><seq>
            <media src="..\A &amp; B\It&apos;s.mp3" tid="{1}"/>
            <media albumTitle="x" src='C:\c.wma'/><media/></seq></body></smil>"#;
        assert_eq!(named_in_wpl(wpl), [r"..\A & B\It's.mp3", r"C:\c.wma"]);
        let pls = "[playlist]\nFile2=b.mp3\nTitle1=One\nFile1 = a=1.mp3\nNumberOfEntries=2";
        assert_eq!(named_in_pls(pls), ["a=1.mp3", "b.mp3"]);
        assert!(is_list(Path::new("x.WPL")) && !is_list(Path::new("x.mp3")));
    }

    #[test]
    fn songs_are_kept_as_lines() {
        let s = Song {
            path: r"C:\a b\c.mp3".into(),
            title: "One\ttwo".into(),
            artist: "Somebody".into(),
            album: "It".into(),
            track: 3,
            year: 1999,
            seconds: 61.5,
            rating: 75,
            added: 1_700_000_000,
            stamp: (12, 34),
            ..Default::default()
        };
        let back = Song::of_line(s.line().trim_end_matches('\n')).unwrap();
        assert_eq!(back.title, "One two");
        assert_eq!(
            Song {
                title: s.title.clone(),
                ..back
            },
            s
        );
        assert!(Song::of_line("nonsense").is_none());
        // Of before there were stars: known, but to be read again.
        let line = s.line();
        let fields: Vec<&str> = line.trim_end().split('\t').collect();
        let old = Song::of_line(&fields[..12].join("\t")).unwrap();
        assert_eq!((old.title.as_str(), old.stamp), ("One two", (0, 0)));
        assert_eq!(s.by(), "Somebody");
        assert!(Song::plain(Path::new("x.MKV")).film());
        assert!(!playable(Path::new("x.txt")));
    }

    #[test]
    fn lists_name_files() {
        let dir = std::env::temp_dir().join(format!("crow-player-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        for f in ["b.mp3", "a.txt", "in/c.FLAC"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        let names: Vec<_> = files_in(std::slice::from_ref(&dir))
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["b.mp3", "c.FLAC"]);
        let list = dir.join("x.m3u");
        std::fs::write(&list, "\u{FEFF}#EXTM3U\r\nin/c.FLAC\r\n\r\nD:\\z.mp3\n").unwrap();
        let files = read_list(&list);
        assert_eq!(files, [dir.join(r"in\c.FLAC"), PathBuf::from(r"D:\z.mp3")]);
        // As older programs write them, and what is no list at all.
        std::fs::write(&list, b"caf\xE9.mp3\r\n").unwrap();
        let name = read_list(&list)[0].to_string_lossy().into_owned();
        assert!(name.ends_with(".mp3") && !name.contains('\u{FFFD}'));
        let mut x = 0x2545_F491u32;
        for _ in 0..200 {
            let b: Vec<u8> = (0..200)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            std::fs::write(&list, b).unwrap();
            let _ = read_list(&list).iter().filter(|p| playable(p)).count();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
