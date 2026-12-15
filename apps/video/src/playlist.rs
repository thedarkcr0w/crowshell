//! What plays after what: the files given, or the films of a folder in Explorer's order
//! (names with numbers in them as numbers), repeated, shuffled. Pure but for reading folders.

use std::path::{Path, PathBuf};

use crate::store::Repeat;

/// What Video opens as films (and sound).
pub const FILMS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "qt", "webm", "flv", "f4v", "ts", "m2ts", "mts", "m2t",
    "tp", "wmv", "asf", "ogv", "ogm", "ogg", "mpg", "mpeg", "mpe", "m1v", "m2v", "vob", "3gp",
    "3g2", "divx", "xvid", "rm", "rmvb", "dv", "mxf", "nut", "y4m", "ivf", "evo", "hevc", "h264",
    "264", "265", "av1", "obu", "amv", "mk3d", "wtv", "dvr-ms",
];

/// Sound only, played when it is given.
pub const SOUNDS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "opus", "oga", "wma", "ac3", "eac3", "dts", "mka", "aiff",
    "aif", "ape", "wv", "tta", "mpc", "alac", "amr",
];

/// Subtitles that go with a film.
pub const SUBTITLES: &[&str] = &[
    "srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "smi", "txt",
];

fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn is_film(p: &Path) -> bool {
    FILMS.contains(&ext(p).as_str())
}

#[cfg(test)]
pub fn is_playable(p: &Path) -> bool {
    let e = ext(p);
    FILMS.contains(&e.as_str()) || SOUNDS.contains(&e.as_str())
}

pub fn is_subtitle(p: &Path) -> bool {
    let e = ext(p);
    SUBTITLES.contains(&e.as_str()) && e != "txt"
}

/// A network stream rather than a file.
pub fn is_url(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    [
        "http://", "https://", "rtsp://", "rtsps://", "rtmp://", "rtmps://", "mms://", "srt://",
        "udp://", "rtp://",
    ]
    .iter()
    .any(|p| l.starts_with(p))
}

/// Explorer's order of names.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    crow_win32::files::natural(a, b)
}

/// The films of a folder, in order.
pub fn folder_films(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_film(p))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    v.sort_by(|a, b| natural(&name(a), &name(b)));
    v
}

/// What is shown of an entry: the file's name, or the address.
pub fn name(entry: &str) -> String {
    if is_url(entry) {
        return entry.to_string();
    }
    Path::new(entry)
        .file_name()
        .map_or_else(|| entry.to_string(), |n| n.to_string_lossy().into_owned())
}

/// What is given (files, folders, addresses) as entries: folders become their films.
pub fn gather(given: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for g in given {
        let p = PathBuf::from(g);
        if is_url(g) {
            out.push(g.clone());
        } else if p.is_dir() {
            out.extend(folder_films(&p));
        } else {
            let abs = std::path::absolute(&p).unwrap_or(p);
            out.push(abs.to_string_lossy().into_owned());
        }
    }
    out
}

/// The list and where it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub items: Vec<String>,
    pub at: Option<usize>,
    /// The order when shuffled: places in `items`.
    order: Vec<usize>,
    seed: u64,
}

impl Playlist {
    /// One file: it and the other films of its folder, the file first in its place. Several:
    /// just those.
    pub fn of(given: &[String]) -> Self {
        let items = gather(given);
        let mut p = Self::default();
        if items.len() == 1 && !is_url(&items[0]) {
            let first = Path::new(&items[0]);
            if let Some(dir) = first.parent()
                && is_film(first)
            {
                let mut all = folder_films(dir);
                if !all.iter().any(|f| f.eq_ignore_ascii_case(&items[0])) {
                    all = items.clone();
                }
                let at = all.iter().position(|f| f.eq_ignore_ascii_case(&items[0]));
                p.items = all;
                p.at = at;
                return p;
            }
        }
        p.at = (!items.is_empty()).then_some(0);
        p.items = items;
        p
    }

    pub fn current(&self) -> Option<&str> {
        self.items.get(self.at?).map(String::as_str)
    }

    /// Adds entries at the end; the first of them is where it is, when asked.
    pub fn add(&mut self, entries: Vec<String>, go: bool) -> Option<usize> {
        let first = self.items.len();
        self.items.extend(entries);
        self.order.clear();
        if go && first < self.items.len() {
            self.at = Some(first);
        }
        (first < self.items.len()).then_some(first)
    }

    pub fn remove(&mut self, i: usize) {
        if i >= self.items.len() {
            return;
        }
        self.items.remove(i);
        self.order.clear();
        self.at = match self.at {
            Some(a) if a == i => None,
            Some(a) if a > i => Some(a - 1),
            a => a,
        };
    }

    fn shuffled(&mut self) -> &[usize] {
        if self.order.len() != self.items.len() {
            // A fixed shuffle for the list, so that "previous" goes back.
            self.seed = self.seed.wrapping_add(0x9E37_79B9_7F4A_7C15) | 1;
            let mut x = self.seed;
            let mut order: Vec<usize> = (0..self.items.len()).collect();
            for i in (1..order.len()).rev() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                order.swap(i, (x % (i as u64 + 1)) as usize);
            }
            self.order = order;
        }
        &self.order
    }

    /// The next one: after the end only with "repeat all"; `by_itself` (the film ended)
    /// stays on the same one with "repeat one".
    pub fn next(&mut self, repeat: Repeat, shuffle: bool, by_itself: bool) -> Option<usize> {
        let n = self.items.len();
        let at = self.at?;
        if by_itself && repeat == Repeat::One {
            return Some(at);
        }
        let next = if shuffle {
            let order = self.shuffled().to_vec();
            let i = order.iter().position(|&o| o == at).unwrap_or(0);
            match order.get(i + 1) {
                Some(&o) => Some(o),
                None if repeat == Repeat::All => order.first().copied(),
                None => None,
            }
        } else if at + 1 < n {
            Some(at + 1)
        } else if repeat == Repeat::All {
            Some(0)
        } else {
            None
        };
        if next.is_some() {
            self.at = next;
        }
        next
    }

    pub fn previous(&mut self, repeat: Repeat, shuffle: bool) -> Option<usize> {
        let n = self.items.len();
        let at = self.at?;
        let prev = if shuffle {
            let order = self.shuffled().to_vec();
            let i = order.iter().position(|&o| o == at).unwrap_or(0);
            match i.checked_sub(1) {
                Some(j) => Some(order[j]),
                None if repeat == Repeat::All => order.last().copied(),
                None => None,
            }
        } else if at > 0 {
            Some(at - 1)
        } else if repeat == Repeat::All {
            n.checked_sub(1)
        } else {
            None
        };
        if prev.is_some() {
            self.at = prev;
        }
        prev
    }
}

/// Subtitle files beside a film that go with it: its name, maybe with a language
/// (`film.en.srt`), and the usual kinds.
pub fn subtitles_beside(film: &str) -> Vec<PathBuf> {
    if is_url(film) {
        return Vec::new();
    }
    let p = Path::new(film);
    let (Some(dir), Some(stem)) = (p.parent(), p.file_stem()) else {
        return Vec::new();
    };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|f| {
            let e = ext(f);
            let name = f.file_stem().map(|s| s.to_string_lossy().to_lowercase());
            matches!(e.as_str(), "srt" | "ass" | "ssa" | "vtt" | "sub" | "idx")
                && name.is_some_and(|n| n == stem || n.starts_with(&format!("{stem}.")))
        })
        .collect();
    // A VobSub is its .idx (with the .sub beside it).
    let idx: Vec<PathBuf> = v.iter().filter(|f| ext(f) == "idx").cloned().collect();
    v.retain(|f| !(ext(f) == "sub" && idx.iter().any(|i| i.with_extension("sub") == *f)));
    v.sort_by(|a, b| natural(&a.to_string_lossy(), &b.to_string_lossy()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Playlist {
        Playlist {
            items: (0..n).map(|i| format!("{i}.mkv")).collect(),
            at: Some(0),
            ..Default::default()
        }
    }

    #[test]
    fn goes_on_and_around() {
        let mut p = list(3);
        assert_eq!(p.next(Repeat::Off, false, true), Some(1));
        assert_eq!(p.next(Repeat::Off, false, true), Some(2));
        assert_eq!(p.next(Repeat::Off, false, true), None);
        assert_eq!(p.next(Repeat::All, false, true), Some(0));
        assert_eq!(p.next(Repeat::One, false, true), Some(0));
        assert_eq!(p.next(Repeat::One, false, false), Some(1));
        assert_eq!(p.previous(Repeat::Off, false), Some(0));
        assert_eq!(p.previous(Repeat::Off, false), None);
        assert_eq!(p.previous(Repeat::All, false), Some(2));
    }

    #[test]
    fn shuffles_every_one_once() {
        let mut p = list(20);
        let mut seen = vec![p.at.unwrap()];
        let first = p.shuffled().to_vec();
        p.at = Some(first[0]);
        seen = vec![first[0]];
        while let Some(i) = p.next(Repeat::Off, true, true) {
            seen.push(i);
        }
        seen.sort();
        assert_eq!(seen, (0..20).collect::<Vec<_>>());
        p.remove(3);
        assert_eq!(p.items.len(), 19);
    }

    #[test]
    fn names_and_kinds() {
        assert!(is_url("https://example.com/a.m3u8"));
        assert!(!is_url(r"C:\a.mkv"));
        assert!(is_film(Path::new("A.MKV")));
        assert!(is_playable(Path::new("a.flac")));
        assert!(!is_film(Path::new("a.flac")));
        assert!(is_subtitle(Path::new("a.srt")));
        assert_eq!(name(r"C:\x\y.mp4"), "y.mp4");
        let mut v = vec!["Ep 10.mkv", "Ep 2.mkv", "Ep 1.mkv"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, ["Ep 1.mkv", "Ep 2.mkv", "Ep 10.mkv"]);
    }

    #[test]
    fn finds_the_folders_films_and_subtitles() {
        let dir = std::env::temp_dir().join(format!("crow-video-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "b 10.mkv",
            "b 9.mp4",
            "notes.txt",
            "b 9.en.srt",
            "b 9.ass",
            "b 9.idx",
            "b 9.sub",
        ] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        let one = dir.join("b 9.mp4").to_string_lossy().into_owned();
        let p = Playlist::of(std::slice::from_ref(&one));
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.at, Some(0));
        assert!(p.items[1].ends_with("b 10.mkv"));
        let subs = subtitles_beside(&one);
        let names: Vec<String> = subs.iter().map(|s| name(&s.to_string_lossy())).collect();
        assert_eq!(names, ["b 9.ass", "b 9.en.srt", "b 9.idx"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
