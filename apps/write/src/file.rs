//! Files: what is in them, and what Write keeps for itself (the files of late, the zoom, and
//! what was not saved when Windows went off) in `%LOCALAPPDATA%\CrowShell\write`.

use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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

/// What is not saved in a window, `unsaved-N.rtf`, for the next time: the PC may go off, or
/// Write. Each window has its own. A file that is open as long as the window is there
/// (`unsaved-N.lock`) says so to the others.
#[derive(Clone)]
pub struct Draft {
    file: PathBuf,
    /// Goes up with each time it is kept or not needed any more: nothing older comes after.
    newest: Arc<Mutex<u64>>,
    _mine: Arc<std::fs::File>,
}

impl Draft {
    pub fn new(dir: &Path) -> Option<Self> {
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        std::fs::create_dir_all(dir).ok()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_nanos());
        let file = dir.join(format!("unsaved-{}-{now}.rtf", std::process::id()));
        let mine = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(DELETE_ON_CLOSE)
            .open(file.with_extension("lock"))
            .ok()?;
        Some(Self {
            file,
            newest: Arc::default(),
            _mine: Arc::new(mine),
        })
    }

    /// Keeps it, as the `n`th.
    pub fn keep(&self, n: u64, bytes: &[u8]) {
        let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        if *newest <= n {
            *newest = n;
            if let Err(e) = crow_win32::saving::whole_with(&self.file, bytes) {
                eprintln!("not kept: {e}");
            }
        }
    }

    /// It is saved, or not wanted.
    pub fn clear(&self, n: u64) {
        let mut newest = self.newest.lock().unwrap_or_else(|e| e.into_inner());
        *newest = n + 1;
        let _ = std::fs::remove_file(&self.file);
    }

    /// Takes over what was not saved in a window that is not there any more.
    pub fn take(&self) -> Option<Vec<Para>> {
        let all = std::fs::read_dir(self.file.parent()?).ok()?.flatten();
        for p in all.map(|e| e.path()) {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            if !name.starts_with("unsaved") || !name.ends_with(".rtf") {
                continue;
            }
            match std::fs::File::open(p.with_extension("lock")) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => continue,
            }
            let b = std::fs::read(&p).unwrap_or_default();
            if let Some(r) = rtf::read(&b)
                && std::fs::rename(&p, &self.file).is_ok()
            {
                return Some(r.paras);
            }
        }
        None
    }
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

    #[test]
    fn what_is_not_saved_stays() {
        let dir = std::env::temp_dir().join(format!("crow-write-draft-{}", std::process::id()));
        let of = |text: &str| {
            let mut d = Doc::default();
            d.insert(text, crate::model::How::Other);
            bytes(&d, Format::Rtf)
        };
        let text = |p: Option<Vec<Para>>| p.map(|p| p[0].text.clone());
        // Two windows; nobody takes what is theirs.
        let a = Draft::new(&dir).unwrap();
        let b = Draft::new(&dir).unwrap();
        a.keep(2, &of("a"));
        a.keep(1, &of("older"));
        b.keep(1, &of("b"));
        let c = Draft::new(&dir).unwrap();
        assert!(c.take().is_none());
        // Both are gone, one after it had been saved.
        b.clear(1);
        b.keep(1, &of("late"));
        drop((a, b));
        assert_eq!(text(c.take()).as_deref(), Some("a"));
        // It is still there when that window goes too, until it is not needed any more.
        drop(c);
        let d = Draft::new(&dir).unwrap();
        assert_eq!(text(d.take()).as_deref(), Some("a"));
        d.clear(0);
        drop(d);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
