//! How Windows runs an older program: as an older Windows, as an administrator, in few colors
//! or a small picture, and who makes it bigger on a sharp display. What the "Compatibility"
//! page of Windows' Properties writes for this user, a list of words for each program; a
//! program's own list elsewhere (Microsoft's) is left alone.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/w8cookbook/compatibility-mode>
//! - <https://learn.microsoft.com/en-us/windows/win32/hidpi/high-dpi-desktop-application-development-on-windows>

use crate::gaming::{LAYERS, key, set_text, text};
use crate::registry::{self, Kind};

/// A choice of a program's: the words of which one, or none, is in its list.
pub type Choice = &'static [(&'static str, &'static str)];

/// The Windows it is told that this is.
pub const WINDOWS: Choice = &[
    ("", "This one"),
    ("WIN8RTM", "8"),
    ("WIN7RTM", "7"),
    ("VISTASP2", "Vista"),
    ("WINXPSP3", "XP"),
];
pub const COLORS: Choice = &[("", "All"), ("16BITCOLOR", "65,536"), ("256COLOR", "256")];
/// Who makes it bigger on a display with a scale.
pub const SCALING: Choice = &[
    ("", "As it says"),
    ("HIGHDPIAWARE", "The program"),
    ("DPIUNAWARE", "Windows"),
    ("GDIDPISCALING DPIUNAWARE", "Windows, sharper"),
];
pub const ADMINISTRATOR: &str = "RUNASADMIN";
pub const SMALL: &str = "640X480";
pub const OWN_FULLSCREEN: &str = "DISABLEDXMAXIMIZEDWINDOWEDMODE";

/// The words for a program that starts by itself as an administrator or the like come after
/// "~"; some are marks of Windows' own ("$ IgnoreFreeLibrary<...>").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Its file.
    pub path: String,
    words: Vec<String>,
}

impl Program {
    /// (Pure; unit tested.)
    fn from_list(path: &str, list: &str) -> Self {
        let words = list.split_whitespace().filter(|w| *w != "~");
        Self {
            path: path.into(),
            words: words.map(String::from).collect(),
        }
    }

    fn list(&self) -> String {
        match self.words.is_empty() {
            true => String::new(),
            false => format!("~ {}", self.words.join(" ")),
        }
    }

    pub fn has(&self, word: &str) -> bool {
        let have = |w: &str| self.words.iter().any(|x| x.eq_ignore_ascii_case(w));
        !word.is_empty() && word.split(' ').all(have)
    }

    /// Which one of `all` it has.
    pub fn chosen(&self, all: Choice) -> usize {
        // The one of most words: "A B" also has "B".
        (0..all.len())
            .filter(|i| self.has(all[*i].0))
            .max_by_key(|i| all[*i].0.split(' ').count())
            .unwrap_or(0)
    }

    fn without(&mut self, word: &str) {
        let gone: Vec<&str> = word.split(' ').collect();
        self.words
            .retain(|w| !gone.iter().any(|g| g.eq_ignore_ascii_case(w)));
    }

    pub fn choose(&mut self, all: Choice, i: usize) {
        for (word, _) in all {
            self.without(word);
        }
        if let Some((word, _)) = all.get(i) {
            let new = word.split(' ').filter(|w| !w.is_empty());
            self.words.extend(new.map(String::from));
        }
    }

    pub fn set(&mut self, word: &str, on: bool) {
        self.without(word);
        if on {
            self.words.push(word.into());
        }
    }

    /// Nothing is said of it any more.
    pub fn forget(&mut self) {
        self.words.clear();
    }

    /// Windows goes by it from the program's next start on.
    pub fn save(&self) -> crate::Result<()> {
        set_text(LAYERS, &self.path, &self.list())
    }
}

/// The programs something was said of.
pub fn programs() -> Vec<Program> {
    let all = registry::values(&key(LAYERS)).unwrap_or_default();
    let mut v: Vec<Program> = all
        .iter()
        .filter(|x| x.kind == Kind::Text && !x.name.is_empty())
        .map(|x| Program::from_list(&x.name, &x.text()))
        .filter(|p| !p.words.is_empty())
        .collect();
    v.sort_by_key(|p| p.path.rsplit('\\').next().unwrap_or("").to_lowercase());
    v
}

pub fn program(path: &str) -> Program {
    Program::from_list(path, &text(LAYERS, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_a_program() {
        let mut p = Program::from_list("a.exe", "~ WIN7RTM RUNASADMIN");
        assert_eq!(p.chosen(WINDOWS), 2);
        assert!(p.has(ADMINISTRATOR) && !p.has(SMALL));
        p.choose(WINDOWS, 4);
        p.set(SMALL, true);
        p.choose(SCALING, 3);
        assert_eq!((p.chosen(WINDOWS), p.chosen(SCALING)), (4, 3));
        assert!(p.list().starts_with("~ ") && !p.list().contains("WIN7RTM"));
        p.choose(SCALING, 2);
        assert_eq!(p.chosen(SCALING), 2);
        p.choose(SCALING, 0);
        p.set(SMALL, false);
        p.set(ADMINISTRATOR, false);
        p.choose(WINDOWS, 0);
        assert_eq!(p.list(), "");
    }
}
