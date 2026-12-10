//! Spelling, by the dictionaries Windows has.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/intl/about-the-spell-checking-api>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/spellcheck/nn-spellcheck-ispellchecker>

use std::ops::Range;

use windows::Win32::Globalization::{
    CORRECTIVE_ACTION_DELETE, GetLocaleInfoEx, GetUserDefaultLocaleName, ISpellChecker,
    ISpellCheckerFactory, LOCALE_SLOCALIZEDDISPLAYNAME, SpellCheckerFactory,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IEnumString,
};
use windows::core::{HSTRING, PWSTR};

/// Looks words up in one language. It loads a dictionary: for a thread of its own, which has
/// a COM apartment.
pub struct Spelling {
    checker: ISpellChecker,
}

fn factory() -> crate::Result<ISpellCheckerFactory> {
    // SAFETY: COM is initialized on this thread (the caller's part; otherwise it fails).
    unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Reads all texts of a list, `most` at most.
fn texts(all: &IEnumString, most: usize) -> Vec<String> {
    let mut out = Vec::new();
    while out.len() < most {
        let mut one = [PWSTR::null()];
        let mut n = 0;
        // SAFETY: room for one text, which is ours to free when one came.
        unsafe {
            let _ = all.Next(&mut one, Some(&mut n));
            if n == 0 || one[0].is_null() {
                break;
            }
            out.extend(one[0].to_string());
            CoTaskMemFree(Some(one[0].as_ptr() as *const _));
        }
    }
    out
}

/// The languages Windows has dictionaries of, such as "en-US"; the user's own first.
pub fn languages() -> Vec<String> {
    let Ok(f) = factory() else { return Vec::new() };
    // SAFETY: a live interface.
    let Ok(all) = (unsafe { f.SupportedLanguages() }) else {
        return Vec::new();
    };
    let mut v = texts(&all, 100);
    v.sort();
    let mut name = [0u16; 85];
    // SAFETY: the buffer is as long as a name can be.
    let n = unsafe { GetUserDefaultLocaleName(&mut name) };
    let own = String::from_utf16_lossy(&name[..(n.max(1) - 1) as usize]);
    if let Some(i) = v.iter().position(|l| l.eq_ignore_ascii_case(&own)) {
        let l = v.remove(i);
        v.insert(0, l);
    }
    v
}

/// What a language is called, such as "English (United States)".
pub fn language_name(tag: &str) -> String {
    let mut b = [0u16; 128];
    let tag16 = HSTRING::from(tag);
    // SAFETY: the buffer's size is passed with it.
    let n = unsafe { GetLocaleInfoEx(&tag16, LOCALE_SLOCALIZEDDISPLAYNAME, Some(&mut b)) };
    if n > 1 {
        String::from_utf16_lossy(&b[..n as usize - 1])
    } else {
        tag.into()
    }
}

impl Spelling {
    pub fn new(language: &str) -> crate::Result<Self> {
        // SAFETY: a live factory, a NUL-terminated text.
        let checker = unsafe { factory()?.CreateSpellChecker(&HSTRING::from(language)) }?;
        Ok(Self { checker })
    }

    /// The parts (bytes) of a text that are wrong.
    pub fn wrong(&self, text: &str) -> Vec<Range<usize>> {
        let mut units = Vec::new();
        // SAFETY: live interfaces, out-pointers that outlive the calls; a text that is
        // NUL-terminated, and has none inside (that would only end it early).
        unsafe {
            let Ok(all) = self.checker.Check(&HSTRING::from(text)) else {
                return Vec::new();
            };
            loop {
                let mut e = None;
                let _ = all.Next(&mut e);
                let Some(e) = e else { break };
                // A word twice in a row is not misspelled.
                if e.CorrectiveAction() == Ok(CORRECTIVE_ACTION_DELETE) {
                    continue;
                }
                if let (Ok(a), Ok(n)) = (e.StartIndex(), e.Length()) {
                    units.push(a as usize..(a + n) as usize);
                }
            }
        }
        to_bytes(text, &units)
    }

    /// What could have been meant, the likeliest first.
    pub fn suggest(&self, word: &str, most: usize) -> Vec<String> {
        // SAFETY: a live interface and a NUL-terminated text.
        match unsafe { self.checker.Suggest(&HSTRING::from(word)) } {
            Ok(all) => texts(&all, most),
            Err(_) => Vec::new(),
        }
    }

    /// Puts a word into the user's own dictionary.
    pub fn add(&self, word: &str) -> crate::Result<()> {
        // SAFETY: as in `suggest`.
        unsafe { self.checker.Add(&HSTRING::from(word)) }
    }

    /// The word is right as long as this lives.
    pub fn ignore(&self, word: &str) -> crate::Result<()> {
        // SAFETY: as in `suggest`.
        unsafe { self.checker.Ignore(&HSTRING::from(word)) }
    }
}

/// Ranges of UTF-16 units, in order, as ranges of bytes.
fn to_bytes(text: &str, units: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::with_capacity(units.len());
    let (mut unit, mut byte) = (0, 0);
    let mut chars = text.chars();
    let mut go = |to: usize| {
        while unit < to {
            let Some(c) = chars.next() else { break };
            unit += c.len_utf16();
            byte += c.len_utf8();
        }
        byte
    };
    for u in units {
        let a = go(u.start);
        let b = go(u.end);
        if a < b {
            out.push(a..b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_bytes() {
        let t = "é 😀 wrng";
        // "wrng" is at unit 5 (é, space, two of the face, space).
        assert_eq!(to_bytes(t, &[0..1, 5..9]), [0..2, 8..12]);
        assert_eq!(&t[8..12], "wrng");
        assert!(to_bytes(t, std::slice::from_ref(&(50..60))).is_empty());
    }

    /// Windows' English dictionary, where there is one.
    #[test]
    fn finds_what_is_wrong() {
        let _com = crate::com::init_mta();
        if !languages().iter().any(|l| l == "en-US") {
            return;
        }
        let s = Spelling::new("en-US").unwrap();
        let t = "This is teh right word, and corect.";
        let bad: Vec<&str> = s.wrong(t).into_iter().map(|r| &t[r]).collect();
        assert_eq!(bad, ["teh", "corect"]);
        assert!(s.suggest("corect", 8).iter().any(|w| w == "correct"));
    }
}
