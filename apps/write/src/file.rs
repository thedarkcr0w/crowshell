//! Files: what is in them, and what Write keeps for itself (the files of late, the zoom, and
//! what was not saved when Windows went off) in `%LOCALAPPDATA%\CrowShell\write`.

use std::path::{Path, PathBuf};

use crow_ui::draft::Draft;
use crow_win32::codepage;

use crate::model::{Doc, Look, Para, Style};
use crate::picture::OBJECT_STR;
use crate::rtf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Rtf,
    /// Text, whose lines end with a line feed only or not, and that begins with a byte order
    /// mark or not.
    Utf8 {
        lf: bool,
        bom: bool,
    },
    /// Big-endian or not, with a mark or not.
    Utf16 {
        lf: bool,
        big: bool,
        bom: bool,
    },
    Ansi {
        lf: bool,
    },
}

pub struct Loaded {
    pub paras: Vec<Para>,
    pub format: Format,
    pub lost: Vec<&'static str>,
    /// When the file was written, as it was read.
    pub stamp: Option<std::time::SystemTime>,
}

/// The largest file that is opened.
const MOST: u64 = 128 << 20;

pub fn is_text(path: &Path) -> bool {
    !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rtf"))
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MOST {
        return Err("too large for Write; Notepad opens it".into());
    }
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    if let Some(r) = rtf::read(&b) {
        return Ok(Loaded {
            paras: r.paras,
            format: Format::Rtf,
            lost: r.lost,
            stamp: meta.modified().ok(),
        });
    }
    // Word's files, PDFs, programs and pictures.
    let known: [&[u8]; 6] = [
        b"PK\x03\x04",
        b"\xD0\xCF\x11\xE0",
        b"%PDF",
        b"MZ",
        b"\x89PNG",
        b"\xFF\xD8\xFF",
    ];
    if known.iter().any(|k| b.starts_with(k)) {
        return Err("Write opens .rtf and text files only".into());
    }
    let (text, format) = decode(b);
    Ok(Loaded {
        paras: lines(&text),
        format,
        lost: Vec::new(),
        stamp: meta.modified().ok(),
    })
}

fn decode(b: Vec<u8>) -> (String, Format) {
    // A byte left over at the end (a cut-off copy) is U+FFFD where it is, as Notepad has it:
    // not left out without a word, and then out of the file when it is saved.
    let utf16 = |b: &[u8], big: bool| {
        let (pairs, odd) = b.as_chunks::<2>();
        let u: Vec<u16> = pairs
            .iter()
            .map(|c| match big {
                true => u16::from_be_bytes(*c),
                false => u16::from_le_bytes(*c),
            })
            .collect();
        let mut s = String::from_utf16_lossy(&u);
        if !odd.is_empty() {
            s.push('\u{FFFD}');
        }
        s
    };
    let (text, kind): (String, fn(bool) -> Format) = match b.as_slice() {
        [0xFF, 0xFE, rest @ ..] => (utf16(rest, false), |lf| Format::Utf16 {
            lf,
            big: false,
            bom: true,
        }),
        [0xFE, 0xFF, rest @ ..] => (utf16(rest, true), |lf| Format::Utf16 {
            lf,
            big: true,
            bom: true,
        }),
        b if looks_utf16(b) == Some(false) => (utf16(b, false), |lf| Format::Utf16 {
            lf,
            big: false,
            bom: false,
        }),
        b if looks_utf16(b) == Some(true) => (utf16(b, true), |lf| Format::Utf16 {
            lf,
            big: true,
            bom: false,
        }),
        _ => match String::from_utf8(b) {
            Ok(s) => match s.strip_prefix('\u{FEFF}') {
                Some(s) => (s.to_string(), |lf| Format::Utf8 { lf, bom: true }),
                None => (s, |lf| Format::Utf8 { lf, bom: false }),
            },
            Err(e) => (codepage::decode(codepage::ansi(), e.as_bytes()), |lf| {
                Format::Ansi { lf }
            }),
        },
    };
    let lf = text.contains('\n') && !text.contains("\r\n");
    (text, kind(lf))
}

/// Text is UTF-16 without saying so when every other byte of its start is zero (as Notepad
/// has it); whether it is big-endian.
fn looks_utf16(b: &[u8]) -> Option<bool> {
    let b = &b[..b.len().min(4096) & !1];
    if b.len() < 4 {
        return None;
    }
    let zeros = |odd: usize| b.iter().skip(odd).step_by(2).filter(|&&c| c == 0).count();
    let (even, odd, n) = (zeros(0), zeros(1), b.len() / 2);
    if odd * 10 > n * 7 && even * 10 < n {
        Some(false)
    } else if even * 10 > n * 7 && odd * 10 < n {
        Some(true)
    } else {
        None
    }
}

/// Text as paragraphs.
fn lines(text: &str) -> Vec<Para> {
    let style = Style {
        font: "Consolas".into(),
        ..Style::default()
    };
    text.replace("\r\n", "\n")
        .split('\n')
        .map(|l| {
            let mut p = Para::new(style.clone(), Look::default());
            p.push(l.trim_end_matches('\r'), &style);
            p
        })
        .collect()
}

/// A document as it is in a file. (Its paragraphs, which a worker can write.)
pub fn bytes(paras: &[impl AsRef<Para>], f: Format) -> Vec<u8> {
    let text = |lf: bool| {
        let all: Vec<&str> = paras.iter().map(|p| p.as_ref().text.as_str()).collect();
        // A picture is not text.
        let t = all.join(if lf { "\n" } else { "\r\n" });
        if t.contains(OBJECT_STR) {
            t.replace(OBJECT_STR, "")
        } else {
            t
        }
    };
    match f {
        Format::Rtf => rtf::write(paras).into_bytes(),
        Format::Utf8 { lf, bom } => {
            let mark = if bom { "\u{FEFF}" } else { "" };
            format!("{mark}{}", text(lf)).into_bytes()
        }
        Format::Utf16 { lf, big, bom } => {
            let mark = if bom { "\u{FEFF}" } else { "" };
            format!("{mark}{}", text(lf))
                .encode_utf16()
                .flat_map(|u| match big {
                    true => u.to_be_bytes(),
                    false => u.to_le_bytes(),
                })
                .collect()
        }
        Format::Ansi { lf } => {
            let t = text(lf);
            match codepage::encode(codepage::ansi(), &t) {
                (b, true) => b,
                // There are letters in it now that it does not have.
                _ => t.into_bytes(),
            }
        }
    }
}

/// Writes a file: a whole new one beside it first, so that there is always one of the two.
pub fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // Into the file that is there: what may be done with it stays as it is.
    let write = |p: &Path| crow_win32::saving::over_with(p, bytes);
    let aside = path.with_extension("crow-saving");
    let safe = path.exists() && write(&aside).is_ok();
    let r = write(path);
    match r {
        Ok(()) => {
            if safe {
                let _ = std::fs::remove_file(&aside);
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let _ = std::fs::remove_file(&aside);
            Err("Windows does not allow it. The file may be read-only.".into())
        }
        Err(e) => {
            // Nothing was written yet when it could not be opened.
            let whole = std::fs::metadata(path).is_ok_and(|m| m.len() == bytes.len() as u64);
            if whole || !safe {
                let _ = std::fs::remove_file(&aside);
                return Err(e.to_string());
            }
            Err(format!("{e}. What you wrote is in {}", aside.display()))
        }
    }
}

/// What a new file could be called: how it begins.
pub fn suggestion(d: &Doc) -> String {
    let first = d
        .paras
        .iter()
        .map(|p| p.text.trim())
        .find(|t| !t.is_empty());
    let bad = |c: char| c.is_control() || c == crate::picture::OBJECT || "<>:\"/\\|?*".contains(c);
    let name: String = first
        .unwrap_or_default()
        .chars()
        .filter(|c| !bad(*c))
        .take(40)
        .collect();
    let name = name.trim().trim_end_matches('.');
    format!("{}.rtf", if name.is_empty() { "Untitled" } else { name })
}

// --- What is kept ---

pub struct Kept {
    pub recent: Vec<PathBuf>,
    pub zoom: f32,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            zoom: 1.0,
        }
    }
}

pub fn folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("CrowShell").join("write"))
}

pub fn kept(dir: &Path) -> Kept {
    let mut k = Kept::default();
    let s = std::fs::read_to_string(dir.join("settings")).unwrap_or_default();
    for line in s.lines() {
        match line.split_once('=') {
            Some(("recent", v)) => k.recent.push(v.into()),
            Some(("zoom", v)) => {
                let v = v.parse().ok().filter(|z| (0.4..=3.0).contains(z));
                k.zoom = v.unwrap_or(1.0);
            }
            _ => {}
        }
    }
    k
}

pub fn keep(dir: &Path, recent: &[PathBuf], zoom: f32) {
    let mut s = format!("zoom={zoom}\n");
    for p in recent {
        s.push_str(&format!("recent={}\n", p.display()));
    }
    let _ = std::fs::create_dir_all(dir);
    // By way of a file beside it: a write cut short (the power, a full disk) leaves the one
    // that was there, not an empty one that forgets the recent files.
    if let Err(e) = crow_win32::saving::whole_with(&dir.join("settings"), s.as_bytes()) {
        eprintln!("settings not kept: {e}");
    }
}

/// What a window that is gone had not saved.
pub fn take_unsaved(d: &Draft) -> Option<Vec<Para>> {
    d.take(|p| Some(rtf::read(&std::fs::read(p).ok()?)?.paras))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stays_as_it_was() {
        let cases: [&[u8]; 9] = [
            b"\xFE\xFF\0a\0\r\0\n\0b",
            b"H\0i\0\r\0\n\0t\0h\0e\0r\0e\0",
            b"\0H\0i\0\r\0\n\0t\0h\0e\0r\0e",
            b"one\r\ntwo\r\n",
            b"\xEF\xBB\xBFcsv;caf\xC3\xA9\r\n",
            b"one\ntwo",
            "caf\u{e9} \u{1F600}\n".as_bytes(),
            b"\xFF\xFEa\0\r\0\n\0b\0",
            b"",
        ];
        for b in cases {
            let (t, f) = decode(b.to_vec());
            let d = Doc::of(lines(&t));
            assert_eq!(bytes(&d.paras, f), b, "{f:?}");
            assert!(d.plain());
            // Letters, not letters and zeros.
            assert!(!t.contains('\0'), "{f:?}");
        }
        let (t, f) = decode(b"caf\xe9".to_vec());
        assert!(matches!(f, Format::Ansi { lf: false }));
        assert_eq!(t.chars().count(), 4);
    }

    /// A byte left over at the end of a UTF-16 file (a cut-off copy) is shown, as Notepad
    /// shows it, not dropped without a word and then left out when the file is saved.
    #[test]
    fn a_byte_left_over_is_shown() {
        for (b, want) in [
            (&b"\xFF\xFEA\0B"[..], "A\u{FFFD}"),
            (b"\xFE\xFF\0AB", "A\u{FFFD}"),
            (b"H\0e\0l\0l\0o\0!", "Hello\u{FFFD}"),
        ] {
            let (t, f) = decode(b.to_vec());
            assert_eq!(t, want, "{f:?}");
        }
    }

    #[test]
    fn names() {
        let mut d = Doc::default();
        assert_eq!(suggestion(&d), "Untitled.rtf");
        d.insert("\n  Dear: sir/madam...", crate::model::How::Other);
        assert_eq!(suggestion(&d), "Dear sirmadam.rtf");
    }

    #[test]
    fn saves() {
        let dir = std::env::temp_dir().join(format!("crow-write-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.txt");
        save(&p, b"one").unwrap();
        save(&p, b"more").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"more");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        keep(&dir, std::slice::from_ref(&p), 1.5);
        let k = kept(&dir);
        assert_eq!((k.recent, k.zoom), (vec![p], 1.5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What is kept is written whole or not at all: when it can't be written, what was there
    /// stays.
    #[test]
    fn kept_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("crow-write-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.rtf");
        keep(&dir, std::slice::from_ref(&p), 2.0);
        // Where the new one would be written first there is a folder: nothing can be.
        std::fs::create_dir_all(dir.join("settings.new")).unwrap();
        keep(&dir, &[], 1.0);
        let k = kept(&dir);
        assert_eq!((k.recent, k.zoom), (vec![p], 2.0));
        std::fs::remove_dir(dir.join("settings.new")).unwrap();
        keep(&dir, &[], 1.0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(kept(&dir).recent.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
