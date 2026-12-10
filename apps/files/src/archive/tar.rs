//! Archives of all other kinds (7z, RAR, TAR, CAB, ISO, ...), read by Windows' own tar.exe
//! (bsdtar). It lists what is in one, and turns one into a plain TAR stream, which is
//! taken apart here: so nothing is written but by us. Plain TAR files, and those packed with
//! gzip, are read without it: it loses names that don't fit this PC's code page, as it does
//! in the rarer kinds of TAR files (xz, bzip2, zstd).
//!
//! <https://learn.microsoft.com/en-us/virtualization/community/team-blog/2017/20171219-tar-and-curl-come-to-windows>

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;

use crow_win32::fileinfo::long;
use crow_win32::{clock, codepage, elevated};

use super::Fail;

const UNIX: u64 = 11_644_473_600;

/// What something in a TAR stream is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    File,
    Folder,
    /// Another name of a file before it.
    Same,
    /// A link, or something of Unix'.
    Other,
}

#[derive(Clone, Debug)]
pub struct Head {
    pub what: What,
    pub name: String,
    /// The file it is the same as.
    pub same: String,
    pub size: u64,
    /// A file time.
    pub modified: Option<u64>,
}

/// Windows' tar, reading an archive. (By the file itself: it doesn't understand every name.)
fn run(file: &Path, args: &[&str]) -> Result<(Child, std::thread::JoinHandle<String>), Fail> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(elevated::system32("tar.exe"))
        .args(args)
        .stdin(File::open(file)?)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| Fail::Other(format!("Windows' tar.exe can't be run: {e}")))?;
    let mut err = child.stderr.take();
    let said = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(e) = &mut err {
            let _ = e.by_ref().take(64 << 10).read_to_end(&mut b);
            let _ = std::io::copy(e, &mut std::io::sink());
        }
        String::from_utf8_lossy(&b).into_owned()
    });
    Ok((child, said))
}

/// What tar said it can't do, in other words.
fn words(said: &str) -> Fail {
    let lower = said.to_lowercase();
    if ["passphrase", "encrypt"].iter().any(|w| lower.contains(w)) {
        return Fail::Other(
            "It has a password. Of those, only ZIP files can be opened here.".into(),
        );
    }
    if lower.contains("unrecognized archive format") {
        return Fail::Other("This kind of archive can't be opened here".into());
    }
    let line = said.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or("The archive is damaged");
    Fail::Other(line.trim_start_matches("tar.exe: ").into())
}

/// Lists an archive by its directory, which is quick; names may have question marks in them
/// where they don't fit this PC's code page.
pub fn list(file: &Path) -> Result<Vec<Head>, Fail> {
    let (mut child, said) = run(file, &["-tvf", "-"])?;
    let mut out = Vec::new();
    if let Some(o) = &mut child.stdout {
        o.read_to_end(&mut out)?;
    }
    let status = child.wait()?;
    let said = said.join().unwrap_or_default();
    let text = codepage::decode(codepage::ansi(), &out);
    let now = clock::now();
    let today = (now.year(), now.month());
    let all: Vec<Head> = text.lines().filter_map(|l| line(l, today)).collect();
    if !status.success() && all.is_empty() {
        return Err(words(&said));
    }
    Ok(all)
}

/// One line of that list: "-rw-r--r--  0 me group  123 Dec 10 11:14 a/b.txt". `today` is
/// this year and month. (Pure; unit tested.)
fn line(l: &str, today: (u16, u16)) -> Option<Head> {
    // The words, and where the rest after each begins.
    let mut words: Vec<(&str, usize)> = Vec::new();
    let mut i = 0;
    while words.len() < 16 {
        let start = i + l[i..].find(|c| c != ' ')?;
        let end = l[start..].find(' ').map_or(l.len(), |n| start + n);
        words.push((&l[start..end], end));
        if end == l.len() {
            break;
        }
        i = end;
    }
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let time = |s: &str| s.len() == 5 && s.as_bytes()[2] == b':' || s.len() == 4 && number(s);
    // The size is what comes before a date. An owner may be of several words.
    let at = (3..words.len().checked_sub(4)?).find(|&i| {
        number(words[i].0)
            && !number(words[i + 1].0)
            && number(words[i + 2].0)
            && time(words[i + 3].0)
    })?;
    let mut name = l.get(words[at + 3].1 + 1..)?;
    let what = match l.as_bytes().first()? {
        b'-' => What::File,
        b'd' => What::Folder,
        b'h' => What::Same,
        _ => What::Other,
    };
    let mut same = "";
    for (kind, mark) in [(What::Other, " -> "), (What::Same, " link to ")] {
        if what == kind
            && let Some((a, b)) = name.split_once(mark)
        {
            (name, same) = (a, b);
        }
    }
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let month = MONTHS.find(words[at + 1].0).map(|i| i as u16 / 3 + 1);
    let modified = month.and_then(|m| {
        let day = words[at + 2].0.parse().ok()?;
        let (year, h, min) = match words[at + 3].0.split_once(':') {
            // Of the last months.
            Some((h, min)) => {
                let year = today.0 - u16::from(m > today.1);
                (year, h.parse().ok()?, min.parse().ok()?)
            }
            None => (words[at + 3].0.parse().ok()?, 0, 0),
        };
        clock::file_time_at((year, m, day), (h, min, 0))
    });
    Some(Head {
        what,
        name: name.into(),
        same: same.into(),
        size: words[at].0.parse().ok()?,
        modified,
    })
}

/// What [`walk`] is to do with something.
pub enum Go<'a> {
    Skip,
    /// Its data goes there.
    To(Box<dyn Write + 'a>),
}

/// A TAR stream, where what is not wanted can be skipped.
trait Source: Read {
    fn skip(&mut self, n: u64) -> std::io::Result<()>;
}

impl Source for std::io::BufReader<File> {
    fn skip(&mut self, n: u64) -> std::io::Result<()> {
        self.seek_relative(i64::try_from(n).map_err(std::io::Error::other)?)
    }
}

impl Source for std::io::BufReader<std::process::ChildStdout> {
    fn skip(&mut self, n: u64) -> std::io::Result<()> {
        past(self, n)
    }
}

fn past(from: &mut dyn Read, n: u64) -> std::io::Result<()> {
    match std::io::copy(&mut from.take(n), &mut std::io::sink())? {
        got if got == n => Ok(()),
        _ => Err(std::io::ErrorKind::UnexpectedEof.into()),
    }
}

/// What a thread unpacks.
struct Piped {
    from: Receiver<std::io::Result<Vec<u8>>>,
    now: Vec<u8>,
    at: usize,
}

impl Read for Piped {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.now.len() {
            match self.from.recv() {
                Ok(next) => (self.now, self.at) = (next?, 0),
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.now.len() - self.at);
        buf[..n].copy_from_slice(&self.now[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Source for Piped {
    fn skip(&mut self, n: u64) -> std::io::Result<()> {
        past(self, n)
    }
}

/// A TAR file that can be read without Windows' tar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Own {
    Plain,
    /// Packed with gzip.
    Gz,
}

pub fn own(file: &Path) -> Option<Own> {
    let is_tar = |b: &[u8]| b.get(257..262) == Some(b"ustar");
    let mut f = File::open(long(file)).ok()?;
    let mut b = Vec::new();
    (&mut f).take(512).read_to_end(&mut b).ok()?;
    if is_tar(&b) {
        return Some(Own::Plain);
    }
    f.rewind().ok()?;
    super::gz_head(&mut f)?;
    let mut head = Vec::new();
    let _ = super::inflate::inflate(&mut f, &mut |p| {
        head.extend_from_slice(&p[..p.len().min(512)]);
        Err(super::zip::stop())
    });
    is_tar(&head).then_some(Own::Gz)
}

/// Goes through all there is in an archive: `each` is asked about each thing, and `on` hears
/// how many bytes went by (false: stop).
pub fn walk<'a>(
    file: &Path,
    each: &mut dyn FnMut(&Head) -> Result<Go<'a>, Fail>,
    on: &mut dyn FnMut(u64) -> bool,
) -> Result<(), Fail> {
    let in_the_middle = || Fail::Other("The archive ends in the middle".into());
    match own(file) {
        Some(Own::Plain) => {
            let mut f = std::io::BufReader::with_capacity(1 << 20, File::open(long(file))?);
            let len = f.get_ref().metadata()?.len();
            let whole = read(&mut f, each, on)?;
            // (Skipping goes on past the end of a file.)
            return match whole || f.stream_position()? == len {
                true => Ok(()),
                false => Err(in_the_middle()),
            };
        }
        Some(Own::Gz) => {
            let mut f = File::open(long(file))?;
            let (tx, from) = std::sync::mpsc::sync_channel(8);
            std::thread::spawn(move || {
                let gone = |_| std::io::Error::other("nobody reads it");
                let r = super::gunzip(&mut f, &mut |p| tx.send(Ok(p.to_vec())).map_err(gone));
                if let Err(e) = r {
                    let _ = tx.send(Err(e));
                }
            });
            let mut p = Piped {
                from,
                now: Vec::new(),
                at: 0,
            };
            if !read(&mut p, each, on)? {
                return Err(in_the_middle());
            }
            // Whether all of it was right, is said at the end.
            std::io::copy(&mut p, &mut std::io::sink())?;
            return Ok(());
        }
        None => {}
    }
    let (mut child, said) = run(file, &["-cf", "-", "--format=pax", "@-"])?;
    let went = match child.stdout.take() {
        Some(o) => read(&mut std::io::BufReader::with_capacity(1 << 20, o), each, on),
        None => Err(Fail::Other("Windows' tar.exe says nothing".into())),
    };
    if went.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let said = said.join().unwrap_or_default();
    match went {
        // (It may not have got rid of what comes after the end.)
        Ok(true) => Ok(()),
        Ok(_) => Err(words(&said)),
        // It ended in the middle: why, is what tar says.
        Err(Fail::Other(_)) if !status.success() && !said.trim().is_empty() => Err(words(&said)),
        Err(e) => Err(e),
    }
}

fn octal(b: &[u8]) -> u64 {
    // Big numbers are written another way.
    if b.first().is_some_and(|b| b & 0x80 != 0) {
        return b[1..].iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
    }
    b.iter()
        .filter(|b| (b'0'..=b'7').contains(*b))
        .fold(0u64, |n, b| n.wrapping_mul(8) + u64::from(b - b'0'))
}

fn text(b: &[u8]) -> String {
    let n = b.iter().position(|b| *b == 0).unwrap_or(b.len());
    match std::str::from_utf8(&b[..n]) {
        Ok(t) => t.into(),
        Err(_) => codepage::decode(codepage::ansi(), &b[..n]),
    }
}

/// The records of a "pax" header: "18 path=a/b.txt\n". (Pure; unit tested.)
fn records(mut b: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Some(sp) = b.iter().position(|b| *b == b' ') {
        let n = std::str::from_utf8(&b[..sp]).ok();
        let Some(n) = n.and_then(|n| n.parse::<usize>().ok()) else {
            break;
        };
        if n <= sp + 1 || n > b.len() {
            break;
        }
        let r = &b[sp + 1..n - 1];
        if let Some(eq) = r.iter().position(|b| *b == b'=') {
            out.push((text(&r[..eq]), text(&r[eq + 1..])));
        }
        b = &b[n..];
    }
    out
}

/// Reads a TAR stream. False: it has no end.
fn read<'a>(
    from: &mut dyn Source,
    each: &mut dyn FnMut(&Head) -> Result<Go<'a>, Fail>,
    on: &mut dyn FnMut(u64) -> bool,
) -> Result<bool, Fail> {
    let mut more: Vec<(String, String)> = Vec::new();
    let mut buf = vec![0u8; 256 << 10];
    loop {
        let mut h = [0u8; 512];
        match from.read_exact(&mut h) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        if h.iter().all(|b| *b == 0) {
            return Ok(true);
        }
        let mut size = octal(&h[124..136]);
        if matches!(h[156], b'x' | b'g' | b'L' | b'K') {
            if size > 16 << 20 {
                return Err(Fail::Other("The archive is damaged".into()));
            }
            let mut b = vec![0; size.next_multiple_of(512) as usize];
            from.read_exact(&mut b)?;
            b.truncate(size as usize);
            match h[156] {
                b'x' => more.extend(records(&b)),
                // GNU's way to say a long name.
                b'L' => more.push(("path".into(), text(&b))),
                b'K' => more.push(("linkpath".into(), text(&b))),
                _ => {}
            }
            continue;
        }
        let of = |k: &str| more.iter().rev().find(|r| r.0 == k).map(|r| r.1.as_str());
        let mut name = text(&h[..100]);
        let prefix = text(&h[345..500]);
        if h[257..263] == *b"ustar\0" && !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        let name = of("path").map_or(name, str::to_string);
        let same = of("linkpath").map_or_else(|| text(&h[157..257]), str::to_string);
        if let Some(n) = of("size").and_then(|s| s.parse().ok()) {
            size = n;
        }
        if size > 1 << 60 {
            return Err(Fail::Other("The archive is damaged".into()));
        }
        let secs = of("mtime").and_then(|s| s.split('.').next()?.parse::<i64>().ok());
        let secs = secs.unwrap_or_else(|| octal(&h[136..148]) as i64);
        let modified = u64::try_from(secs.saturating_add(UNIX as i64))
            .ok()
            .map(|s| s.saturating_mul(10_000_000));
        let what = match h[156] {
            _ if more.iter().any(|r| r.0.starts_with("GNU.sparse")) => What::Other,
            b'0' | 0 | b'7' if name.ends_with('/') => What::Folder,
            b'0' | 0 | b'7' => What::File,
            b'5' => What::Folder,
            b'1' => What::Same,
            _ => What::Other,
        };
        more.clear();
        let head = Head {
            what,
            name,
            same,
            size: if what == What::File { size } else { 0 },
            modified: modified.filter(|_| secs != 0),
        };
        let mut go = each(&head)?;
        let mut left = size;
        if let Go::Skip = go {
            from.skip(size.next_multiple_of(512))?;
            if !on(0) {
                return Err(Fail::Stopped);
            }
            continue;
        }
        while left > 0 {
            let n = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = from.read(&mut buf[..n])?;
            if n == 0 {
                return Ok(false);
            }
            if let Go::To(w) = &mut go {
                w.write_all(&buf[..n])?;
            }
            left -= n as u64;
            if !on(n as u64) {
                return Err(Fail::Stopped);
            }
        }
        if let Go::To(w) = &mut go {
            w.flush()?;
        }
        let pad = size.next_multiple_of(512) - size;
        from.read_exact(&mut buf[..pad as usize])?;
        // Also where there is nothing but names.
        if !on(0) {
            return Err(Fail::Stopped);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_the_list() {
        let of = |l| line(l, (2026, 12)).unwrap();
        let h = of("-rw-rw-rw-  0 0      0           6 Dec 10 11:14 t/my  file.txt");
        assert_eq!(
            (h.name.as_str(), h.size, h.what),
            ("t/my  file.txt", 6, What::File)
        );
        let t = crow_win32::clock::from_file_time(h.modified.unwrap()).unwrap();
        assert_eq!(
            (t.year(), t.month(), t.hour(), t.minute()),
            (2026, 12, 11, 14)
        );
        let h = of("drwxrwxrwx  0 Domain Users staff 0 Feb  3  2021 t/");
        assert_eq!((h.name.as_str(), h.what), ("t/", What::Folder));
        let h = of("lrwxrwxrwx  0 me me 0 Feb  3  2021 a -> b/c");
        assert_eq!((h.name.as_str(), h.what), ("a", What::Other));
        let h = of("hrw-r--r--  0 me me 0 Feb  3  2021 a link to b/c");
        assert_eq!((h.name.as_str(), h.same.as_str()), ("a", "b/c"));
        // The clock of another country: no date, but a name.
        let h = of("-rw-rw-rw-  0 0 0  6 déc. 10 11:14 x");
        assert_eq!((h.name.as_str(), h.modified), ("x", None));
        assert!(line("", (2026, 1)).is_none());
        assert!(line("junk", (2026, 1)).is_none());
    }

    #[test]
    fn headers_with_records() {
        let r = records(b"17 path=a/\xC3\xA4.txt\n19 size=1234567890\n");
        assert_eq!(r[0], ("path".into(), "a/ä.txt".into()));
        assert_eq!(r.len(), 2);
        assert!(records(b"99 path=x\n").is_empty());
        assert!(records(b"").is_empty());
        assert_eq!(octal(b"0000644\0"), 0o644);
        assert_eq!(octal(&[0x80, 0, 0, 1, 0]), 256);
    }
}
