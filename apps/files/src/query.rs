//! What is typed into the filter field, as Explorer's search box takes it: words, "*.jpg",
//! `kind:picture`, `ext:pdf`, `size:>10mb`, `date:today`, and `-word` for what isn't wanted.
//! The names of things are English here; everything else is part of a name.

use crow_win32::clock;

use crate::listing::Entry;

const KB: u64 = 1 << 10;
const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Term {
    /// Part of the name.
    Word(String),
    /// The whole name, with `*` and `?`.
    Shape(String),
    /// Files with one of these extensions.
    Ext(Vec<String>),
    Folder,
    /// Bytes, from and to.
    Size(u64, u64),
    /// Days since 1970, from and to: changed, or made.
    Changed(i64, i64),
    Made(i64, i64),
}

/// What is looked for.
#[derive(Clone, Debug, Default)]
pub struct Query {
    /// All of it, as part of a name.
    whole: String,
    /// What has to be so, or must not.
    terms: Vec<(bool, Term)>,
}

/// Kinds of files and their extensions.
const KINDS: &[(&[&str], &str)] = &[
    (
        &["picture", "pictures", "image", "images", "photo", "photos"],
        "jpg jpeg jpe jfif png gif bmp dib tif tiff webp heic heif avif svg ico raw dng cr2 cr3 \
         nef arw orf rw2 psd",
    ),
    (
        &["music", "audio", "song", "songs", "sound"],
        "mp3 flac wav wma m4a aac ogg oga opus aiff aif alac mid midi",
    ),
    (
        &["video", "videos", "movie", "movies", "film", "films"],
        "mp4 m4v mkv avi mov wmv webm mpg mpeg mts m2ts ts flv 3gp vob ogv",
    ),
    (
        &["document", "documents", "doc", "docs"],
        "doc docx docm odt rtf txt md pdf xls xlsx xlsm ods csv ppt pptx odp epub tex wpd pages \
         xps",
    ),
    (
        &["program", "programs", "app", "apps"],
        "exe msi bat cmd com ps1 msix appx",
    ),
    (
        &["archive", "archives", "compressed"],
        "zip 7z rar tar gz tgz bz2 tbz xz txz zst cab iso",
    ),
    (&["link", "links", "shortcut", "shortcuts"], "lnk url"),
];

/// "10mb", "1,5 GB", "300" (bytes).
fn bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    let digits = s.find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',');
    let (n, unit) = s.split_at(digits.unwrap_or(s.len()));
    let n: f64 = n.replace(',', ".").parse().ok()?;
    let unit = match unit.trim() {
        "" | "b" => 1,
        "k" | "kb" => KB,
        "m" | "mb" => MB,
        "g" | "gb" => GB,
        "t" | "tb" => GB << 10,
        _ => return None,
    };
    (n >= 0.0).then_some((n * unit as f64) as u64)
}

fn sizes(v: &str) -> Option<(u64, u64)> {
    Some(match v {
        "empty" => (0, 0),
        "tiny" => (1, 16 * KB),
        "small" => (16 * KB + 1, MB),
        "medium" => (MB + 1, 128 * MB),
        "large" => (128 * MB + 1, GB),
        "huge" => (GB + 1, 4 * GB),
        "gigantic" => (4 * GB + 1, u64::MAX),
        _ => {
            if let Some((a, b)) = v.split_once("..") {
                (bytes(a)?, bytes(b)?)
            } else if let Some(n) = v.strip_prefix(">=") {
                (bytes(n)?, u64::MAX)
            } else if let Some(n) = v.strip_prefix("<=") {
                (0, bytes(n)?)
            } else if let Some(n) = v.strip_prefix('>') {
                (bytes(n)?.saturating_add(1), u64::MAX)
            } else if let Some(n) = v.strip_prefix('<') {
                (0, bytes(n)?.checked_sub(1)?)
            } else {
                let n = bytes(v.strip_prefix('=').unwrap_or(v))?;
                // "10mb" is about that.
                (n, n.saturating_add(n / 10))
            }
        }
    })
}

/// The days of "2024", "2024-05" or "2024-05-17", the first and the last.
fn dates(s: &str) -> Option<(i64, i64)> {
    let parts: Vec<&str> = s.split(['-', '/', '.']).collect();
    let n = |i: usize| parts.get(i).and_then(|p| p.parse::<u16>().ok());
    let year = n(0).filter(|y| (1601..9999).contains(y))?;
    let day = clock::day_number;
    match parts.len() {
        1 => Some((day(year, 1, 1), day(year, 12, 31))),
        2 | 3 => {
            let month = n(1).filter(|m| (1..=12).contains(m))?;
            let days = clock::days_in_month(year, month);
            match parts.len() {
                2 => Some((day(year, month, 1), day(year, month, days))),
                _ => {
                    let d = n(2).filter(|d| (1..=days).contains(d))?;
                    Some((day(year, month, d), day(year, month, d)))
                }
            }
        }
        _ => None,
    }
}

fn days(v: &str, today: i64) -> Option<(i64, i64)> {
    let (y, m, _) = clock::date_of(today);
    // Days since the week began; 1970 did on a Thursday.
    let into = (today + 4 - i64::from(clock::first_day_of_week())).rem_euclid(7);
    let week = today - into;
    let month = |y: u16, m: u16| {
        let last = clock::days_in_month(y, m);
        (clock::day_number(y, m, 1), clock::day_number(y, m, last))
    };
    let year = |y: u16| (clock::day_number(y, 1, 1), clock::day_number(y, 12, 31));
    Some(match v.replace([' ', '_'], "").as_str() {
        "today" => (today, today),
        "yesterday" => (today - 1, today - 1),
        "thisweek" | "week" => (week, week + 6),
        "lastweek" => (week - 7, week - 1),
        "thismonth" | "month" => month(y, m),
        "lastmonth" if m == 1 => month(y - 1, 12),
        "lastmonth" => month(y, m - 1),
        "thisyear" | "year" => year(y),
        "lastyear" => year(y - 1),
        _ => {
            if let Some((a, b)) = v.split_once("..") {
                (dates(a)?.0, dates(b)?.1)
            } else if let Some(d) = v.strip_prefix(">=") {
                (dates(d)?.0, i64::MAX)
            } else if let Some(d) = v.strip_prefix("<=") {
                (i64::MIN, dates(d)?.1)
            } else if let Some(d) = v.strip_prefix('>') {
                (dates(d)?.1 + 1, i64::MAX)
            } else if let Some(d) = v.strip_prefix('<') {
                (i64::MIN, dates(d)?.0 - 1)
            } else {
                dates(v.strip_prefix('=').unwrap_or(v))?
            }
        }
    })
}

fn extensions(list: &str) -> Vec<String> {
    let all = list.split([' ', ';', ',', '|']);
    let all = all.map(|e| e.trim_start_matches(['*', '.']).to_string());
    all.filter(|e| !e.is_empty()).collect()
}

/// One word of it, in lowercase. `quoted`: it is a word and nothing else.
fn term(t: &str, quoted: bool, today: i64) -> Term {
    let word = || Term::Word(t.to_string());
    if quoted {
        return word();
    }
    if let Some((name, v)) = t.split_once(':')
        && !v.is_empty()
    {
        let known = match name {
            "ext" | "extension" | "fileext" => Some(Term::Ext(extensions(v))),
            "kind" | "type" | "filetype" => match v {
                "folder" | "folders" | "directory" => Some(Term::Folder),
                _ => {
                    let mut all = KINDS.iter();
                    let of = all.find(|(names, _)| names.contains(&v));
                    match of {
                        Some((_, list)) => Some(Term::Ext(extensions(list))),
                        None => Some(Term::Ext(extensions(v))),
                    }
                }
            },
            "size" => sizes(v).map(|(a, b)| Term::Size(a, b)),
            "date" | "datemodified" | "modified" => {
                days(v, today).map(|(a, b)| Term::Changed(a, b))
            }
            "datecreated" | "created" => days(v, today).map(|(a, b)| Term::Made(a, b)),
            "name" | "filename" => return term(v, false, today),
            _ => None,
        };
        if let Some(t) = known {
            return t;
        }
    }
    if t.contains(['*', '?']) {
        return Term::Shape(t.to_string());
    }
    word()
}

/// The words of a text, those in quotes whole: the word, whether it isn't wanted, and whether
/// it was in quotes.
fn split(text: &str) -> Vec<(String, bool, bool)> {
    let mut out = Vec::new();
    let mut c = text.chars().peekable();
    while let Some(&first) = c.peek() {
        if first.is_whitespace() {
            c.next();
            continue;
        }
        let mut not = false;
        if first == '-' {
            c.next();
            not = c.peek().is_some_and(|n| !n.is_whitespace() && *n != '-');
            if !not {
                // A dash by itself is part of names.
                out.push(("-".into(), false, true));
                continue;
            }
        }
        let quoted = c.next_if_eq(&'"').is_some();
        let mut word = String::new();
        // `name:"two words"` has its quotes inside.
        let mut inside = quoted;
        while let Some(&n) = c.peek() {
            if n == '"' {
                c.next();
                inside = !inside;
                if quoted {
                    break;
                }
            } else if n.is_whitespace() && !inside {
                break;
            } else {
                word.push(n);
                c.next();
            }
        }
        if !word.is_empty() {
            out.push((word, not, quoted));
        }
    }
    out
}

/// Whether a name looks like this, with `*` for anything and `?` for one character.
/// (Pure; unit tested.)
fn looks_like(name: &str, shape: &str) -> bool {
    let (n, s): (Vec<char>, Vec<char>) = (name.chars().collect(), shape.chars().collect());
    let (mut i, mut k) = (0, 0);
    // Where the last star is, and how much of the name it has taken so far.
    let mut star: Option<(usize, usize)> = None;
    while i < n.len() {
        if k < s.len() && s[k] == '*' {
            star = Some((k, i));
            k += 1;
        } else if k < s.len() && (s[k] == '?' || s[k] == n[i]) {
            (i, k) = (i + 1, k + 1);
        } else if let Some((at, taken)) = star {
            star = Some((at, taken + 1));
            (i, k) = (taken + 1, at + 1);
        } else {
            return false;
        }
    }
    s[k..].iter().all(|c| *c == '*')
}

impl Query {
    pub fn new(text: &str) -> Self {
        let now = clock::now();
        let today = clock::day_number(now.year(), now.month(), now.day());
        Self::on(text, today)
    }

    fn on(text: &str, today: i64) -> Self {
        let text = text.trim().to_lowercase();
        let terms = split(&text);
        let terms = terms
            .into_iter()
            .map(|(w, not, quoted)| (!not, term(&w, quoted, today)));
        Self {
            terms: terms.collect(),
            whole: text.clone(),
        }
    }

    /// Nothing is looked for.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    pub fn finds(&self, e: &Entry) -> bool {
        let lower = e.lower();
        !self.is_empty()
            && (lower.contains(&self.whole)
                || self.terms.iter().all(|(so, t)| *so == t.holds(e, &lower)))
    }
}

impl Term {
    fn holds(&self, e: &Entry, lower: &str) -> bool {
        let within = |t: Option<u64>, a: i64, b: i64| {
            let l = t.and_then(clock::from_file_time);
            let day = l.map(|l| clock::day_number(l.year(), l.month(), l.day()));
            day.is_some_and(|d| (a..=b).contains(&d))
        };
        match self {
            Term::Word(w) => lower.contains(w.as_str()),
            Term::Shape(s) => looks_like(lower, s),
            Term::Ext(v) => !e.is_dir && v.contains(&e.ext()),
            Term::Folder => e.is_dir,
            Term::Size(a, b) => e.size.is_some_and(|n| (*a..=*b).contains(&n)),
            Term::Changed(a, b) => within(e.modified, *a, *b),
            Term::Made(a, b) => within(e.created.or(e.modified), *a, *b),
        }
    }
}

/// For the tests of others: whether a name alone is found.
#[cfg(test)]
pub fn finds_name(name: &str, query: &str) -> bool {
    Query::new(query).finds(&Entry {
        name: name.into(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(day: (u16, u16, u16)) -> i64 {
        clock::day_number(day.0, day.1, day.2)
    }

    fn file(name: &str, size: u64, day: (u16, u16, u16)) -> Entry {
        Entry {
            name: name.into(),
            size: Some(size),
            modified: clock::file_time_at(day, (12, 0, 0)),
            ..Default::default()
        }
    }

    #[test]
    fn words_and_shapes() {
        let f = finds_name;
        assert!(f("2024 tax return.pdf", "Tax 2024"));
        assert!(!f("tax return.pdf", "Tax 2024"));
        assert!(f("Résumé.docx", "RÉS"));
        assert!(f("New folder (2)", "folder (2"));
        assert!(f("a - b.txt", "a - b") && f("a - b.txt", "b - a"));
        assert!(f("Photo.JPG", "*.jpg") && !f("Photo.jpeg", "*.jpg"));
        assert!(f("IMG_0042.png", "img_00?2.*") && !f("IMG_0052x.png", "img_00?2.*"));
        assert!(f("aaab", "a*ab") && f("x", "*") && !f("", "?"));
        assert!(f("a b c", "\"b c\"") && !f("c b", "\"b c\""));
        assert!(f("beach.jpg", "-copy") && !f("beach - copy.jpg", "beach -copy"));
        assert!(!f("anything", "   ") && !f("a.txt", "nonsense:x"));
    }

    #[test]
    fn kinds_sizes_and_days() {
        let today = on((2026, 12, 10)); // a Thursday
        let f = file("Beach.JPG", 12 * MB, (2026, 12, 9));
        let yes = |q: &str| Query::on(q, today).finds(&f);
        assert!(yes("kind:picture") && yes("ext:.jpg") && yes("type:jpg;png"));
        assert!(!yes("kind:music") && !yes("kind:folder") && !yes("-kind:picture"));
        assert!(yes("size:>10mb") && yes("size:10mb..1gb") && yes("size:medium"));
        assert!(!yes("size:<10mb") && !yes("size:<0") && !yes("size:bogus"));
        assert!(yes("date:yesterday") && yes("date:thisweek") && yes("date:2026-12"));
        assert!(!yes("date:today") && yes("date:<2026-12-10") && !yes("date:>2026-12-09"));
        assert!(yes("date:2025..2026") && !yes("date:lastmonth") && !yes("date:2026-13"));
        assert!(yes("beach kind:photo size:>1mb") && !yes("tree kind:photo"));
        let folder = Entry {
            is_dir: true,
            ..file("x.jpg", 0, (2026, 1, 1))
        };
        assert!(Query::on("kind:folder", today).finds(&folder));
        assert!(!Query::on("kind:picture", today).finds(&folder));
    }

    #[test]
    fn odd_things_typed() {
        for q in [
            "\"",
            "-",
            "--",
            ":",
            "size:",
            "*",
            "a:\"",
            "-\"",
            "date:>",
            "size:999999999tb",
        ] {
            let q = Query::new(q);
            q.finds(&file("a", 1, (2026, 1, 1)));
        }
        assert!(dates("2024-02-30").is_none() && dates("x").is_none());
        // The first month's last is a year before.
        let (a, _) = days("lastmonth", on((2026, 1, 5))).unwrap();
        assert_eq!(a, on((2025, 12, 1)));
    }
}
