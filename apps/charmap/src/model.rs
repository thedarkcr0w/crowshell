//! What the character map shows: the characters of a font by block, what is searched for, and
//! what is kept for the next time.

use std::path::PathBuf;

use crow_win32::unicode;

/// A part of Unicode, and where its characters start among those shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Block {
    pub name: String,
    pub start: usize,
}

/// The characters of some ranges that something is seen of.
pub fn characters(ranges: &[(u32, u32)]) -> Vec<char> {
    ranges
        .iter()
        .flat_map(|(a, b)| *a..=*b)
        .filter(|c| unicode::seen(*c))
        .filter_map(char::from_u32)
        .collect()
}

/// Everything in Unicode that has a name.
pub fn everything() -> Vec<char> {
    (0x20..0x32000)
        .filter(|c| unicode::seen(*c))
        .filter_map(char::from_u32)
        .filter(|c| !('\u{E000}'..='\u{F8FF}').contains(c))
        .collect()
}

/// The blocks of characters that are in order.
pub fn blocks(chars: &[char]) -> Vec<Block> {
    let mut v: Vec<Block> = Vec::new();
    let mut last = None;
    for (i, c) in chars.iter().enumerate() {
        let b = unicode::block(*c as u32);
        if last != Some(b) {
            last = Some(b);
            v.push(Block {
                name: unicode::block_name(b),
                start: i,
            });
        }
    }
    v
}

/// What is searched for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Query {
    /// These characters, or the ones of these codes.
    These(Vec<char>),
    /// Words of the name.
    Words(Vec<String>),
}

impl Query {
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        if t.is_empty() {
            return None;
        }
        let hex = |s: &str| {
            let n = u32::from_str_radix(s, 16).ok()?;
            char::from_u32(n).filter(|c| unicode::seen(*c as u32))
        };
        let lower = t.to_lowercase();
        let coded = ["u+", "\\u", "0x", "&#x"]
            .iter()
            .find_map(|p| lower.strip_prefix(p))
            .and_then(|s| hex(s.trim_matches(['{', '}', ';'])));
        let plain = || {
            let is = (4..=6).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_hexdigit());
            is.then(|| hex(t)).flatten()
        };
        let decimal = || {
            let n: u32 = lower
                .strip_prefix("&#")?
                .trim_end_matches(';')
                .parse()
                .ok()?;
            char::from_u32(n)
        };
        if let Some(c) = coded.or_else(decimal) {
            return Some(Query::These(vec![c]));
        }
        // "face" and "dead" are words, too.
        if let Some(c) = plain().filter(|_| t.bytes().any(|b| b.is_ascii_digit())) {
            return Some(Query::These(vec![c]));
        }
        if t.chars().count() <= 3 && !t.is_ascii() || t.chars().count() == 1 {
            return Some(Query::These(t.chars().collect()));
        }
        Some(Query::Words(
            t.to_uppercase()
                .split_whitespace()
                .map(String::from)
                .collect(),
        ))
    }

    /// The ones of `chars` that fit, the best first. Words: those with a name that has them
    /// all; a name that has one as a whole word comes first.
    pub fn find(&self, chars: &[char]) -> Vec<char> {
        const MOST: usize = 4000;
        let words = match self {
            Query::These(v) => return v.clone(),
            Query::Words(w) => w,
        };
        let mut found: Vec<(bool, usize, char)> = Vec::new();
        for c in chars {
            let Some(name) = unicode::name(*c as u32) else {
                continue;
            };
            if !words.iter().all(|w| name.contains(w.as_str())) {
                continue;
            }
            let whole = words.iter().all(|w| name.split([' ', '-']).any(|n| n == w));
            found.push((!whole, name.len(), *c));
            if found.len() >= MOST {
                break;
            }
        }
        found.sort();
        found.into_iter().map(|f| f.2).collect()
    }
}

/// What is kept for the next time.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Kept {
    /// Empty: any font that has the character.
    pub font: String,
    /// The newest first.
    pub recent: Vec<char>,
    pub favorites: Vec<char>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            font: "Segoe UI".into(),
            recent: Vec::new(),
            favorites: Vec::new(),
        }
    }
}

const RECENT: usize = 60;

impl Kept {
    pub fn path() -> Option<PathBuf> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(local.join("CrowShell").join("charmap.ini"))
    }

    pub fn parse(text: &str) -> Self {
        let mut k = Self::default();
        let codes = |v: &str| -> Vec<char> {
            v.split_whitespace()
                .filter_map(|c| char::from_u32(u32::from_str_radix(c, 16).ok()?))
                .collect()
        };
        for (name, v) in text.lines().filter_map(|l| l.split_once('=')) {
            match name.trim() {
                "font" => k.font = v.trim().into(),
                "recent" => k.recent = codes(v),
                "favorites" => k.favorites = codes(v),
                _ => {}
            }
        }
        k
    }

    pub fn to_text(&self) -> String {
        let codes = |v: &[char]| {
            let v: Vec<String> = v.iter().map(|c| format!("{:X}", *c as u32)).collect();
            v.join(" ")
        };
        format!(
            "font = {}\nrecent = {}\nfavorites = {}\n",
            self.font,
            codes(&self.recent),
            codes(&self.favorites)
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

    /// It was used.
    pub fn used(&mut self, c: char) {
        self.recent.retain(|r| *r != c);
        self.recent.insert(0, c);
        self.recent.truncate(RECENT);
    }

    pub fn toggle_favorite(&mut self, c: char) {
        match self.favorites.iter().position(|f| *f == c) {
            Some(i) => {
                self.favorites.remove(i);
            }
            None => self.favorites.push(c),
        }
    }
}

/// How a character is written in other places: what, and how.
pub fn written(c: char) -> Vec<(&'static str, String)> {
    let mut b = [0u8; 4];
    let bytes: Vec<String> = c
        .encode_utf8(&mut b)
        .bytes()
        .map(|b| format!("{b:02X}"))
        .collect();
    vec![
        ("Unicode", format!("U+{:04X}", c as u32)),
        ("HTML", format!("&#x{:X};", c as u32)),
        ("UTF-8", bytes.join(" ")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_in_order() {
        let v = characters(&[(0x00, 0x7F), (0x3B1, 0x3B3)]);
        assert_eq!(v[0], ' ');
        assert!(!v.contains(&'\u{7F}'));
        let b = blocks(&v);
        let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Basic Latin", "Greek And Coptic"]);
        assert_eq!(v[b[1].start], '\u{3B1}');
    }

    #[test]
    fn queries() {
        let these = |t, c| assert_eq!(Query::parse(t), Some(Query::These(vec![c])), "{t}");
        these("U+20AC", '\u{20AC}');
        these("20ac", '\u{20AC}');
        these("&#x20AC;", '\u{20AC}');
        these("&#8364;", '\u{20AC}');
        these("\u{20AC}", '\u{20AC}');
        these("a", 'a');
        assert!(matches!(Query::parse("face"), Some(Query::Words(_))));
        assert!(matches!(Query::parse("euro"), Some(Query::Words(_))));
        assert_eq!(Query::parse("  "), None);
    }

    #[test]
    fn finds_by_name() {
        let all = characters(&[(0x20, 0x2FF), (0x2000, 0x22FF)]);
        let found = Query::parse("euro sign").unwrap().find(&all);
        assert_eq!(found.first(), Some(&'\u{20AC}'));
        let arrows = Query::parse("arrow left").unwrap().find(&all);
        assert!(arrows.contains(&'\u{2190}') || arrows.contains(&'\u{2194}'));
    }

    #[test]
    fn kept_for_the_next_time() {
        let mut k = Kept::default();
        k.used('a');
        k.used('b');
        k.used('a');
        assert_eq!(k.recent, ['a', 'b']);
        k.toggle_favorite('\u{1F426}');
        assert_eq!(Kept::parse(&k.to_text()), k);
        k.toggle_favorite('\u{1F426}');
        assert!(k.favorites.is_empty());
        k.font.clear();
        assert_eq!(Kept::parse(&k.to_text()), k);
    }

    #[test]
    fn how_it_is_written() {
        let w = written('\u{20AC}');
        assert_eq!(w[0].1, "U+20AC");
        assert_eq!(w[2].1, "E2 82 AC");
    }
}
