//! Files: what is in them, and what Write keeps for itself (the files of late, the zoom, and
//! what was not saved when Windows went off) in `%LOCALAPPDATA%\CrowShell\write`.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use crow_win32::codepage;

use crate::model::{Doc, Look, Para, Pos, Style};
use crate::rtf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Rtf,
    /// Text, whose lines end with a line feed only or not.
    Utf8 {
        lf: bool,
    },
    Utf16 {
        lf: bool,
    },
    Ansi {
        lf: bool,
    },
}

pub struct Loaded {
    pub paras: Vec<Para>,
    pub format: Format,
    pub lost: Vec<&'static str>,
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
    })
}

fn decode(b: Vec<u8>) -> (String, Format) {
    let (text, kind): (String, fn(bool) -> Format) = match b.as_slice() {
        [0xFF, 0xFE, rest @ ..] => {
            let u: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            (String::from_utf16_lossy(&u), |lf| Format::Utf16 { lf })
        }
        _ => match String::from_utf8(b) {
            Ok(s) => {
                let s = s.strip_prefix('\u{FEFF}').map(String::from).unwrap_or(s);
                (s, |lf| Format::Utf8 { lf })
            }
            Err(e) => (codepage::decode(codepage::ansi(), e.as_bytes()), |lf| {
                Format::Ansi { lf }
            }),
        },
    };
    let lf = text.contains('\n') && !text.contains("\r\n");
    (text, kind(lf))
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

/// A document as it is in a file.
pub fn bytes(d: &Doc, f: Format) -> Vec<u8> {
    let text = |lf: bool| {
        let t = d.text((Pos::default(), d.end()));
        if lf { t.replace("\r\n", "\n") } else { t }
    };
    match f {
        Format::Rtf => rtf::write(&d.paras).into_bytes(),
        Format::Utf8 { lf } => text(lf).into_bytes(),
        Format::Utf16 { lf } => "\u{FEFF}"
            .encode_utf16()
            .chain(text(lf).encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect(),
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
    let write = |p: &Path| -> std::io::Result<()> {
        // Into the file that is there: what may be done with it stays as it is.
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(p)?;
        f.write_all(bytes)?;
        f.sync_all()
    };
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
    let bad = |c: char| c.is_control() || "<>:\"/\\|?*".contains(c);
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
    if let Err(e) = std::fs::write(dir.join("settings"), s) {
        eprintln!("settings not kept: {e}");
    }
}

pub fn keep_unsaved(dir: &Path, d: &Doc) {
    let _ = std::fs::create_dir_all(dir);
    if let Err(e) = std::fs::write(dir.join("unsaved.rtf"), bytes(d, Format::Rtf)) {
        eprintln!("not kept: {e}");
    }
}

/// What was not saved the last time, once.
pub fn take_unsaved(dir: &Path) -> Option<Vec<Para>> {
    let p = dir.join("unsaved.rtf");
    let b = std::fs::read(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    Some(rtf::read(&b)?.paras)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stays_as_it_was() {
        let cases: [&[u8]; 5] = [
            b"one\r\ntwo\r\n",
            b"one\ntwo",
            "caf\u{e9} \u{1F600}\n".as_bytes(),
            b"\xFF\xFEa\0\r\0\n\0b\0",
            b"",
        ];
        for b in cases {
            let (t, f) = decode(b.to_vec());
            let d = Doc::of(lines(&t));
            assert_eq!(bytes(&d, f), b, "{f:?}");
            assert!(d.plain());
        }
        let (t, f) = decode(b"caf\xe9".to_vec());
        assert!(matches!(f, Format::Ansi { lf: false }));
        assert_eq!(t.chars().count(), 4);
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
}
