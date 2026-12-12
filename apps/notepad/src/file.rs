//! Reading and writing files: what they are encoded in and how their lines end, both kept as
//! they were found. Slow for large files: on a worker.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use crow_win32::codepage;

use crate::text::Text;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Windows' own code page.
    Ansi,
}

impl Encoding {
    pub const ALL: [Self; 5] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Ansi,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Ansi => "ANSI",
        }
    }

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eol {
    Crlf,
    Lf,
    Cr,
}

impl Eol {
    pub const ALL: [Self; 3] = [Self::Crlf, Self::Lf, Self::Cr];

    pub fn name(self) -> &'static str {
        match self {
            Self::Crlf => "Windows (CRLF)",
            Self::Lf => "Unix (LF)",
            Self::Cr => "Old Mac (CR)",
        }
    }

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }

    /// What Enter types. Lines that end in CR alone end in LF while they are edited.
    pub fn typed(self) -> &'static str {
        match self {
            Self::Crlf => "\r\n",
            Self::Lf | Self::Cr => "\n",
        }
    }
}

pub struct Loaded {
    pub text: Text,
    pub encoding: Encoding,
    pub eol: Eol,
    pub stamp: Option<SystemTime>,
}

pub fn stamp(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

pub fn load(path: &Path) -> std::io::Result<Loaded> {
    let stamp = stamp(path);
    let bytes = std::fs::read(path)?;
    let (text, encoding, eol) = decode(bytes);
    Ok(Loaded {
        text,
        encoding,
        eol,
        stamp,
    })
}

/// Reads what Notepad kept itself: always UTF-8, whatever it looks like.
pub fn load_kept(path: &Path) -> std::io::Result<Loaded> {
    let bytes = std::fs::read(path)?;
    let (text, encoding, eol) = match String::from_utf8(bytes) {
        Ok(s) => (Text::from(s), Encoding::Utf8, Eol::Crlf),
        Err(e) => decode(e.into_bytes()),
    };
    Ok(Loaded {
        text,
        encoding,
        eol,
        stamp: None,
    })
}

/// Text is UTF-16 without saying so when every other byte of its start is zero.
fn looks_utf16(b: &[u8]) -> Option<Encoding> {
    let b = &b[..b.len().min(4096) & !1];
    if b.len() < 4 {
        return None;
    }
    let zeros = |odd: usize| b.iter().skip(odd).step_by(2).filter(|&&c| c == 0).count();
    let (even, odd, n) = (zeros(0), zeros(1), b.len() / 2);
    if odd * 10 > n * 7 && even * 10 < n {
        Some(Encoding::Utf16Le)
    } else if even * 10 > n * 7 && odd * 10 < n {
        Some(Encoding::Utf16Be)
    } else {
        None
    }
}

/// UTF-16 as text. What is not (half of a pair, or a byte left over at the end of a file with
/// an odd length) is U+FFFD, shown where it is: nothing is left out without a word.
fn from_utf16(b: &[u8], big: bool) -> String {
    let (pairs, odd) = b.as_chunks::<2>();
    let units = pairs.iter().map(|&c| {
        if big {
            u16::from_be_bytes(c)
        } else {
            u16::from_le_bytes(c)
        }
    });
    let mut s: String = char::decode_utf16(units)
        .map(|c| c.unwrap_or('\u{FFFD}'))
        .collect();
    if !odd.is_empty() {
        s.push('\u{FFFD}');
    }
    s
}

/// Works out what a file's bytes say.
pub fn decode(bytes: Vec<u8>) -> (Text, Encoding, Eol) {
    let (s, from, encoding) = match bytes.as_slice() {
        [0xFF, 0xFE, rest @ ..] => (from_utf16(rest, false), 0, Encoding::Utf16Le),
        [0xFE, 0xFF, rest @ ..] => (from_utf16(rest, true), 0, Encoding::Utf16Be),
        b => match looks_utf16(b) {
            Some(e) => (from_utf16(b, e == Encoding::Utf16Be), 0, e),
            None => match String::from_utf8(bytes) {
                Ok(s) if s.starts_with('\u{FEFF}') => (s, 3, Encoding::Utf8Bom),
                Ok(s) => (s, 0, Encoding::Utf8),
                Err(e) => {
                    let s = codepage::decode(codepage::ansi(), e.as_bytes());
                    (s, 0, Encoding::Ansi)
                }
            },
        },
    };
    let eol = match s.find('\n') {
        Some(0) => Eol::Lf,
        Some(i) if s.as_bytes()[i - 1] == b'\r' => Eol::Crlf,
        Some(_) => Eol::Lf,
        None if s.contains('\r') => Eol::Cr,
        None => Eol::Crlf,
    };
    let s = if eol == Eol::Cr {
        s.replace('\r', "\n")
    } else {
        s
    };
    (Text::from_part(Arc::new(s), from), encoding, eol)
}

/// Why a file could not be written.
#[derive(Debug)]
pub enum Failed {
    /// The encoding does not have all the characters of the text.
    Lossy,
    Io(std::io::Error),
    /// Another program wrote the file since it was read (when it was, then).
    Changed(SystemTime),
}

impl From<std::io::Error> for Failed {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

fn write(text: &Text, encoding: Encoding, eol: Eol, out: &mut impl Write) -> Result<(), Failed> {
    match encoding {
        Encoding::Utf8Bom => out.write_all(&[0xEF, 0xBB, 0xBF])?,
        Encoding::Utf16Le => out.write_all(&[0xFF, 0xFE])?,
        Encoding::Utf16Be => out.write_all(&[0xFE, 0xFF])?,
        Encoding::Utf8 | Encoding::Ansi => {}
    }
    for p in text.pieces() {
        let cr;
        let p = if eol == Eol::Cr {
            cr = p.replace("\r\n", "\n").replace('\n', "\r");
            cr.as_str()
        } else {
            p
        };
        match encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => out.write_all(p.as_bytes())?,
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let big = encoding == Encoding::Utf16Be;
                let bytes: Vec<u8> = p
                    .encode_utf16()
                    .flat_map(|u| {
                        if big {
                            u.to_be_bytes()
                        } else {
                            u.to_le_bytes()
                        }
                    })
                    .collect();
                out.write_all(&bytes)?;
            }
            Encoding::Ansi => {
                let (bytes, whole) = codepage::encode(codepage::ansi(), p);
                if !whole {
                    return Err(Failed::Lossy);
                }
                out.write_all(&bytes)?;
            }
        }
    }
    Ok(())
}

/// Writes the file in place, so that what else Windows knows about it (permissions, links)
/// stays; returns when it was written.
/// Writes `text` into `path`, unless the file was written since `read` (when it was read).
pub fn save(
    path: &Path,
    text: &Text,
    encoding: Encoding,
    eol: Eol,
    read: Option<SystemTime>,
) -> Result<Option<SystemTime>, Failed> {
    if let Some(read) = read
        && let Some(now) = stamp(path)
        && now != read
    {
        return Err(Failed::Changed(now));
    }
    crow_win32::saving::over(path, |mut out| write(text, encoding, eol, &mut out))?;
    Ok(stamp(path))
}

/// The same text with all its lines ending the same way.
pub fn with_eol(text: &Text, eol: Eol) -> Text {
    let s: String = text.pieces().collect();
    let s = s.replace("\r\n", "\n");
    Text::from(match eol {
        Eol::Crlf => s.replace('\n', "\r\n"),
        Eol::Lf | Eol::Cr => s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(t: &Text) -> String {
        t.pieces().collect()
    }

    fn there_and_back(bytes: &[u8], text: &str, e: Encoding, l: Eol) {
        let (t, enc, eol) = decode(bytes.to_vec());
        assert_eq!((all(&t).as_str(), enc, eol), (text, e, l));
        let mut out = Vec::new();
        write(&t, enc, eol, &mut out).unwrap();
        // A file without a mark may get one.
        let out = match e {
            Encoding::Utf16Le | Encoding::Utf16Be if out.len() > bytes.len() => out[2..].to_vec(),
            _ => out,
        };
        assert_eq!(out, bytes);
    }

    #[test]
    fn files_come_back_as_they_were() {
        there_and_back(b"", "", Encoding::Utf8, Eol::Crlf);
        there_and_back(b"a\r\nb", "a\r\nb", Encoding::Utf8, Eol::Crlf);
        there_and_back(b"a\nb\r\nc", "a\nb\r\nc", Encoding::Utf8, Eol::Lf);
        there_and_back(b"a\rb", "a\nb", Encoding::Utf8, Eol::Cr);
        there_and_back("\u{FEFF}é\n".as_bytes(), "é\n", Encoding::Utf8Bom, Eol::Lf);
        there_and_back(
            &[0xFF, 0xFE, 0x41, 0, 0x3D, 0xD8, 0, 0xDE],
            "A😀",
            Encoding::Utf16Le,
            Eol::Crlf,
        );
        there_and_back(&[0xFE, 0xFF, 0, 0x41], "A", Encoding::Utf16Be, Eol::Crlf);
        there_and_back(b"H\0e\0l\0l\0o\0", "Hello", Encoding::Utf16Le, Eol::Crlf);
        let (t, e, _) = decode(b"caf\xE9 ol\xE9".to_vec());
        assert_eq!((all(&t).chars().count(), e), (8, Encoding::Ansi));
    }

    /// A byte left over at the end of a UTF-16 file is shown, not dropped without a word.
    #[test]
    fn a_byte_left_over_is_shown() {
        let (t, e, _) = decode(vec![0xFF, 0xFE, 0x41, 0, 0x42]);
        assert_eq!((all(&t).as_str(), e), ("A\u{FFFD}", Encoding::Utf16Le));
        let (t, e, _) = decode(vec![0xFE, 0xFF, 0, 0x41, 0x42]);
        assert_eq!((all(&t).as_str(), e), ("A\u{FFFD}", Encoding::Utf16Be));
        let (t, e, _) = decode(b"H\0e\0l\0l\0o\0!".to_vec());
        assert_eq!((all(&t).as_str(), e), ("Hello\u{FFFD}", Encoding::Utf16Le));
        // Saved, it is a character of its own, and read again the same.
        let (t, e, l) = decode(vec![0xFF, 0xFE, 0x41, 0, 0x42]);
        let mut out = Vec::new();
        write(&t, e, l, &mut out).unwrap();
        assert_eq!(out, [0xFF, 0xFE, 0x41, 0, 0xFD, 0xFF]);
    }

    #[test]
    fn says_what_ansi_cannot_hold() {
        let t = Text::from("日本 😀");
        let r = write(&t, Encoding::Ansi, Eol::Lf, &mut Vec::new());
        // Unless the PC's own code page is a Japanese one, there is no such character.
        if let Err(e) = r {
            assert!(matches!(e, Failed::Lossy));
        }
    }

    #[test]
    fn line_ends_change() {
        let t = Text::from("a\r\nb\nc");
        assert_eq!(all(&with_eol(&t, Eol::Lf)), "a\nb\nc");
        assert_eq!(all(&with_eol(&t, Eol::Crlf)), "a\r\nb\r\nc");
    }

    #[test]
    fn saves_in_place() {
        let p = std::env::temp_dir().join(format!("crow-notepad-{}.txt", std::process::id()));
        std::fs::write(&p, "a much longer text than the next").unwrap();
        let r = save(&p, &Text::from("é\r\n"), Encoding::Utf8, Eol::Crlf, None);
        assert!(r.unwrap().is_some());
        assert_eq!(std::fs::read(&p).unwrap(), "é\r\n".as_bytes());
        // What an encoding does not have leaves the file alone.
        let r = save(&p, &Text::from("日本 😀"), Encoding::Ansi, Eol::Crlf, None);
        if r.is_err() {
            assert_eq!(std::fs::read(&p).unwrap(), "é\r\n".as_bytes());
        }
        let _ = std::fs::remove_file(&p);
    }

    /// Another program's changes are found where the file is written, not on the window's
    /// thread (which a share that is gone would keep waiting).
    #[test]
    fn saving_over_what_another_program_wrote() {
        let p = std::env::temp_dir().join(format!("crow-notepad-o-{}.txt", std::process::id()));
        std::fs::write(&p, "theirs").unwrap();
        let read = stamp(&p).unwrap() - std::time::Duration::from_secs(9);
        let r = save(
            &p,
            &Text::from("mine"),
            Encoding::Utf8,
            Eol::Crlf,
            Some(read),
        );
        assert!(matches!(r, Err(Failed::Changed(t)) if Some(t) == stamp(&p)));
        assert_eq!(std::fs::read(&p).unwrap(), b"theirs");
        let now = stamp(&p);
        assert!(save(&p, &Text::from("mine"), Encoding::Utf8, Eol::Crlf, now).is_ok());
        assert_eq!(std::fs::read(&p).unwrap(), b"mine");
        let _ = std::fs::remove_file(&p);
    }

    /// Any bytes are some text, and text saved and read again is the same.
    #[test]
    fn any_file_comes_back() {
        use crate::fuzz::{Rng, rounds};
        for seed in 0..rounds(2000) {
            let mut g = Rng::new(seed);
            let b = match g.below(3) {
                0 => g.bytes(40),
                1 => g
                    .text(&["a", "é", "\r\n", "\n", "\r", "日"], 12)
                    .into_bytes(),
                _ => g.damaged(b"\xFF\xFEa\0\r\0\n\0=\xD8\0\xDEb\0"),
            };
            let (t, enc, eol) = decode(b.clone());
            let mut out = Vec::new();
            if write(&t, enc, eol, &mut out).is_err() {
                assert_eq!(enc, Encoding::Ansi);
                continue;
            }
            let (t2, _, _) = decode(out);
            assert_eq!(all(&t2), all(&t), "{seed} {b:x?}");
        }
    }
}
