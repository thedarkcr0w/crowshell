//! Unpacking what was downloaded: what is in a ZIP is looked at first, and only one that
//! stays in its folder is given to Windows' `tar.exe`.
//!
//! <https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT>

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crow_win32::elevated;

/// The most a list of files may be, bytes.
const MOST: u64 = 16 << 20;

/// What is in a ZIP.
struct Entry {
    name: String,
    link: bool,
}

fn u16_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?).into())
}

fn u32_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?).into())
}

fn entries(path: &Path) -> Option<Vec<Entry>> {
    let mut f = File::open(path).ok()?;
    let len = f.seek(SeekFrom::End(0)).ok()?;
    // Where the list is, is written at the end, before a comment.
    let tail = len.min(65_557);
    f.seek(SeekFrom::Start(len - tail)).ok()?;
    let mut end = Vec::new();
    f.read_to_end(&mut end).ok()?;
    let at = (0..end.len().saturating_sub(21))
        .rev()
        .find(|&i| end[i..].starts_with(b"PK\x05\x06"))?;
    let e = &end[at..];
    let (count, size, start) = (u16_at(e, 10)?, u32_at(e, 12)?, u32_at(e, 16)?);
    if size > MOST || start + size > len {
        return None;
    }
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut list = vec![0; size as usize];
    f.read_exact(&mut list).ok()?;
    let mut out = Vec::new();
    let mut i = 0;
    for _ in 0..count {
        if !list.get(i..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let h = &list[i..];
        let (made_by, mode) = (u16_at(h, 4)?, u32_at(h, 38)? >> 16);
        let (n, extra, comment) = (u16_at(h, 28)?, u16_at(h, 30)?, u16_at(h, 32)?);
        let name = h.get(46..46 + n as usize)?;
        out.push(Entry {
            name: String::from_utf8(name.to_vec()).ok()?,
            // Made on Unix, whose links have their own kind.
            link: made_by >> 8 == 3 && mode & 0xF000 == 0xA000,
        });
        i += 46 + (n + extra + comment) as usize;
    }
    Some(out)
}

/// Whether a name stays in the folder it is unpacked into (pure; unit tested).
fn stays(name: &str) -> bool {
    let odd = |c: char| c.is_control() || "<>:\"|?*".contains(c);
    if name.is_empty() || name.starts_with(['/', '\\']) || name.contains(odd) {
        return false;
    }
    name.split(['/', '\\'])
        // "x/" is a folder; Windows takes "..." and ".. " for "..".
        .all(|p| p.is_empty() || !p.trim_end_matches([' ', '.']).is_empty())
}

/// Looks whether everything in a ZIP stays in the folder it is unpacked into.
pub fn check(path: &Path) -> Result<usize, String> {
    let all = entries(path).ok_or("It is not a ZIP")?;
    match all.iter().find(|e| e.link || !stays(&e.name)) {
        Some(e) => Err(format!("There is something odd in it: {}", e.name)),
        None => Ok(all.len()),
    }
}

/// Unpacks a ZIP into a folder that is there.
pub fn unpack(path: &Path, into: &Path) -> Result<(), String> {
    check(path)?;
    let (from, to) = (path.to_string_lossy(), into.to_string_lossy());
    let args = ["-xf", &*from, "-C", &*to];
    let (code, _) = elevated::says(&elevated::system32("tar.exe"), &args)
        .map_err(|e| format!("It can't be unpacked: {e}"))?;
    match code {
        0 => Ok(()),
        n => Err(format!("It can't be unpacked (tar says {n})")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::download::tests::temp;

    fn crc(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |c, b| {
            (0..8).fold(c ^ u32::from(*b), |c, _| {
                (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
            })
        })
    }

    /// A ZIP of files that are not packed.
    pub fn make(files: &[(&str, &[u8])], mode: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut list = Vec::new();
        for (name, data) in files {
            let at = out.len() as u32;
            let mut common = Vec::new();
            for w in [20u16, 0, 0, 0, 0x21] {
                common.extend(w.to_le_bytes());
            }
            common.extend(crc(data).to_le_bytes());
            common.extend((data.len() as u32).to_le_bytes());
            common.extend((data.len() as u32).to_le_bytes());
            common.extend((name.len() as u16).to_le_bytes());
            common.extend(0u16.to_le_bytes());
            out.extend(b"PK\x03\x04");
            out.extend(&common);
            out.extend(name.as_bytes());
            out.extend(*data);
            list.extend(b"PK\x01\x02");
            list.extend([20, if mode > 0 { 3 } else { 0 }]);
            list.extend(&common);
            list.extend([0; 6]); // comment, disk, inner attributes
            list.extend((mode << 16).to_le_bytes());
            list.extend(at.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let (n, at) = (files.len() as u16, out.len() as u32);
        out.extend(&list);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend(n.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn names_that_stay() {
        for good in ["a.dll", "bin/a.dll", "bin\\a.dll", "bin/", "a..b", ".x"] {
            assert!(stays(good), "{good}");
        }
        for bad in [
            "",
            "/a",
            "\\a",
            "\\\\server\\a",
            "C:\\a",
            "C:a",
            "../a",
            "a/../../b",
            "a\\..\\b",
            "a/.. /b",
            "a/.../b",
            "a:stream",
            "a\0b",
        ] {
            assert!(!stays(bad), "{bad}");
        }
    }

    #[test]
    fn unpacks_what_stays_and_nothing_else() {
        let (zip, dir) = (temp("a.zip"), temp("out"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&zip, make(&[("llama-server.exe", b"hi"), ("d/x", b"x")], 0)).unwrap();
        assert_eq!(check(&zip), Ok(2));
        unpack(&zip, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("llama-server.exe")).unwrap(), b"hi");
        assert_eq!(std::fs::read(dir.join("d").join("x")).unwrap(), b"x");
        std::fs::write(&zip, make(&[("ok", b""), ("../evil.exe", b"x")], 0)).unwrap();
        assert!(unpack(&zip, &dir).is_err());
        assert!(!dir.parent().unwrap().join("evil.exe").exists());
        // A link to somewhere else.
        std::fs::write(&zip, make(&[("link", b"C:/Windows")], 0xA1FF)).unwrap();
        assert!(check(&zip).is_err());
        std::fs::write(&zip, b"no zip at all").unwrap();
        assert!(check(&zip).is_err());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_file(zip);
    }
}
