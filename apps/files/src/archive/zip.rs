//! ZIP files: what is in them (by their directory at the end, so a big one opens at once),
//! unpacking, and writing them.
//!
//! - <https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT>
//! - <https://www.winzip.com/en/support/aes-encryption/> (the one with a password)

use std::fs::File;
use std::io::{BufReader, BufWriter, Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::path::Path;

use crow_win32::cipher::{Counter, Seal, key_of};
use crow_win32::{clock, codepage};

use super::deflate::deflate;
use super::inflate::{WINDOW, inflate};
use super::{Fail, On, stopped};

/// More things than this in one file are too many.
const MOST: usize = 2_000_000;
const BIG: u64 = 0xFFFF_FFFF;
/// Names are UTF-8; sizes come after the data; a password is needed.
const UTF8: u16 = 0x800;
const AFTER: u16 = 8;
const LOCKED: u16 = 1;
/// 100 ns between 1601 and 1970.
const UNIX: u64 = 116_444_736_000_000_000;

/// One thing in a ZIP file, as its directory has it.
#[derive(Clone, Debug, Default)]
pub struct Raw {
    made: u16,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    pub packed: u64,
    pub size: u64,
    name: Vec<u8>,
    extra: Vec<u8>,
    comment: Vec<u8>,
    inner: u16,
    attrs: u32,
    offset: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Directory {
    pub all: Vec<Raw>,
    /// There are as many as there should be.
    pub whole: bool,
    comment: Vec<u8>,
    /// Where the archive begins in the file (programs that unpack themselves).
    shift: u64,
}

fn damaged() -> Error {
    Error::new(ErrorKind::InvalidData, "The archive is damaged")
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    b.get(i..i + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from(u16_at(b, i)) | u32::from(u16_at(b, i + 2)) << 16
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from(u32_at(b, i)) | u64::from(u32_at(b, i + 4)) << 32
}

/// The fields of an "extra" part.
fn fields(extra: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut rest = extra;
    std::iter::from_fn(move || {
        if rest.len() < 4 {
            return None;
        }
        let (id, n) = (u16_at(rest, 0), usize::from(u16_at(rest, 2)));
        let data = rest.get(4..4 + n)?;
        rest = &rest[4 + n..];
        Some((id, data))
    })
}

fn field(extra: &[u8], id: u16) -> Option<&[u8]> {
    fields(extra).find(|f| f.0 == id).map(|f| f.1)
}

fn without(extra: &[u8], ids: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    for (id, data) in fields(extra).filter(|f| !ids.contains(&f.0)) {
        out.extend(id.to_le_bytes());
        out.extend((data.len() as u16).to_le_bytes());
        out.extend(data);
    }
    out
}

impl Raw {
    /// Its name as it is written there.
    pub fn name(&self) -> String {
        if self.flags & UTF8 != 0 {
            return String::from_utf8_lossy(&self.name).into_owned();
        }
        // Info-ZIP's own place for it.
        if let Some(f) = field(&self.extra, 0x7075)
            && f.len() > 5
            && u32_at(f, 1) == crc32(0, &self.name)
            && let Ok(t) = std::str::from_utf8(&f[5..])
        {
            return t.into();
        }
        match std::str::from_utf8(&self.name) {
            Ok(t) => t.into(),
            Err(_) => codepage::decode(codepage::oem(), &self.name),
        }
    }

    pub fn is_dir(&self) -> bool {
        self.name.ends_with(b"/")
            || self.name.ends_with(b"\\")
            || self.attrs & 0x10 != 0 && self.size == 0
    }

    /// A link of Unix', which is no file here.
    pub fn is_link(&self) -> bool {
        self.made >> 8 == 3 && self.attrs >> 28 == 0xA
    }

    pub fn locked(&self) -> bool {
        self.flags & LOCKED != 0
    }

    /// When it was changed, as a file time.
    pub fn modified(&self) -> Option<u64> {
        if let Some(f) = field(&self.extra, 0x000A)
            && f.len() >= 16
            && u16_at(f, 4) == 1
        {
            return Some(u64_at(f, 8));
        }
        if let Some(f) = field(&self.extra, 0x5455)
            && f.len() >= 5
            && f[0] & 1 != 0
        {
            let t = i64::from(u32_at(f, 1) as i32);
            return u64::try_from(t * 10_000_000 + UNIX as i64).ok();
        }
        let (d, t) = (self.date, self.time);
        clock::file_time_at(
            (1980 + (d >> 9), d >> 5 & 15, d & 31),
            (t >> 11, t >> 5 & 63, (t & 31) * 2),
        )
    }

    /// WinZip's encryption: how strong, what packed it, and which version.
    fn aes(&self) -> Option<(u8, u16, u16)> {
        let f = field(&self.extra, 0x9901).filter(|f| f.len() >= 7)?;
        Some((f[4], u16_at(f, 5), u16_at(f, 0)))
    }

    /// Whether [`unpack`] can unpack it.
    pub fn known(&self) -> bool {
        let method = match self.method {
            99 => self.aes().map_or(99, |a| a.1),
            m => m,
        };
        matches!(method, 0 | 8) && self.flags & 0x40 == 0
    }
}

impl Directory {
    pub fn read(f: &mut File) -> Result<Self> {
        let len = f.metadata()?.len();
        let n = len.min(22 + 0xFFFF);
        let mut tail = vec![0; n as usize];
        f.seek(SeekFrom::Start(len - n))?;
        f.read_exact(&mut tail)?;
        let last = tail.len().checked_sub(22).ok_or_else(damaged)?;
        let end = (0..=last).rev().find(|&i| {
            tail[i..].starts_with(b"PK\x05\x06")
                && i + 22 + usize::from(u16_at(&tail, i + 20)) <= tail.len()
        });
        let end = end.ok_or_else(|| Error::other("This is no ZIP file, or only part of one"))?;
        let e = &tail[end..];
        let comment = e[22..22 + usize::from(u16_at(e, 20))].to_vec();
        let mut count = u64::from(u16_at(e, 10));
        let mut size = u64::from(u32_at(e, 12));
        let mut offset = u64::from(u32_at(e, 16));
        let mut stop = len - n + end as u64;
        // The bigger kind has bigger numbers in a place of its own.
        let wide = count == 0xFFFF || size == BIG || offset == BIG;
        if wide && stop >= 20 {
            let mut loc = [0; 20];
            f.seek(SeekFrom::Start(stop - 20))?;
            f.read_exact(&mut loc)?;
            if loc.starts_with(b"PK\x06\x07") {
                let mut e = [0; 56];
                for at in [u64_at(&loc, 8), stop.saturating_sub(76)] {
                    f.seek(SeekFrom::Start(at))?;
                    if f.read_exact(&mut e).is_ok() && e.starts_with(b"PK\x06\x06") {
                        (count, size) = (u64_at(&e, 32), u64_at(&e, 40));
                        offset = u64_at(&e, 48);
                        stop = at;
                        break;
                    }
                }
            }
        }
        let begin = stop.checked_sub(size).ok_or_else(damaged)?;
        let shift = begin.checked_sub(offset).ok_or_else(damaged)?;
        if count > MOST as u64 || size > 1 << 30 {
            return Err(Error::other("There is too much in this archive"));
        }
        let mut d = vec![0; size as usize];
        f.seek(SeekFrom::Start(begin))?;
        f.read_exact(&mut d)?;
        let mut all = Vec::new();
        let mut rest = &d[..];
        while rest.starts_with(b"PK\x01\x02") && rest.len() >= 46 {
            let n = usize::from(u16_at(rest, 28));
            let x = usize::from(u16_at(rest, 30));
            let c = usize::from(u16_at(rest, 32));
            if rest.len() < 46 + n + x + c {
                return Err(damaged());
            }
            let mut r = Raw {
                made: u16_at(rest, 4),
                flags: u16_at(rest, 8),
                method: u16_at(rest, 10),
                time: u16_at(rest, 12),
                date: u16_at(rest, 14),
                crc: u32_at(rest, 16),
                packed: u64::from(u32_at(rest, 20)),
                size: u64::from(u32_at(rest, 24)),
                inner: u16_at(rest, 36),
                attrs: u32_at(rest, 38),
                offset: u64::from(u32_at(rest, 42)),
                name: rest[46..46 + n].to_vec(),
                extra: rest[46 + n..46 + n + x].to_vec(),
                comment: rest[46 + n + x..46 + n + x + c].to_vec(),
            };
            if let Some(f) = field(&r.extra, 1) {
                let mut i = 0;
                let mut next = |v: u64| {
                    if v == BIG && i + 8 <= f.len() {
                        i += 8;
                        u64_at(f, i - 8)
                    } else {
                        v
                    }
                };
                let (size, packed, offset) = (next(r.size), next(r.packed), next(r.offset));
                (r.size, r.packed, r.offset) = (size, packed, offset);
            }
            if r.packed > len {
                return Err(damaged());
            }
            all.push(r);
            if all.len() > MOST {
                return Err(Error::other("There is too much in this archive"));
            }
            rest = &rest[46 + n + x + c..];
        }
        if all.is_empty() && count > 0 {
            return Err(damaged());
        }
        Ok(Self {
            // (Some programs count no further than 65,535.)
            whole: all.len() as u64 & 0xFFFF == count & 0xFFFF,
            all,
            comment,
            shift,
        })
    }

    /// Where an item's data begins, and the extra part before it.
    fn data(&self, f: &mut File, r: &Raw) -> Result<(u64, Vec<u8>)> {
        let at = r.offset.checked_add(self.shift).ok_or_else(damaged)?;
        f.seek(SeekFrom::Start(at))?;
        let mut h = [0; 30];
        f.read_exact(&mut h).map_err(|_| damaged())?;
        if !h.starts_with(b"PK\x03\x04") {
            return Err(damaged());
        }
        let (n, x) = (u64::from(u16_at(&h, 26)), usize::from(u16_at(&h, 28)));
        f.seek(SeekFrom::Current(n as i64))?;
        let mut extra = vec![0; x];
        f.read_exact(&mut extra).map_err(|_| damaged())?;
        Ok((at + 30 + n + x as u64, extra))
    }
}

// --- Checksums ------------------------------------------------------------------------------

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut j = 1;
    while j < 8 {
        let mut i = 0;
        while i < 256 {
            t[j][i] = t[0][(t[j - 1][i] & 0xFF) as usize] ^ (t[j - 1][i] >> 8);
            i += 1;
        }
        j += 1;
    }
    t
}

static CRC: [[u32; 256]; 8] = tables();

fn crc_step(c: u32, b: u8) -> u32 {
    CRC[0][usize::from(c as u8 ^ b)] ^ (c >> 8)
}

/// The checksum of what had the checksum `c` with `data` after it.
pub fn crc32(c: u32, data: &[u8]) -> u32 {
    let mut c = !c;
    let (eights, rest) = data.as_chunks::<8>();
    for b in eights {
        let lo = c ^ u32_at(b, 0);
        let hi = u32_at(b, 4);
        let t = |j: usize, v: u32| CRC[j][(v & 0xFF) as usize];
        c = t(7, lo)
            ^ t(6, lo >> 8)
            ^ t(5, lo >> 16)
            ^ t(4, lo >> 24)
            ^ t(3, hi)
            ^ t(2, hi >> 8)
            ^ t(1, hi >> 16)
            ^ t(0, hi >> 24);
    }
    for &b in rest {
        c = crc_step(c, b);
    }
    !c
}

// --- Passwords ------------------------------------------------------------------------------

/// The old encryption.
struct Keys([u32; 3]);

impl Keys {
    fn new(password: &[u8]) -> Self {
        let mut k = Self([0x1234_5678, 0x2345_6789, 0x3456_7890]);
        for &b in password {
            k.add(b);
        }
        k
    }

    fn add(&mut self, b: u8) {
        let k = &mut self.0;
        k[0] = crc_step(k[0], b);
        k[1] = k[1]
            .wrapping_add(k[0] & 0xFF)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        k[2] = crc_step(k[2], (k[1] >> 24) as u8);
    }

    fn stream(&self) -> u8 {
        let t = (self.0[2] | 2) & 0xFFFF;
        (t.wrapping_mul(t ^ 1) >> 8) as u8
    }

    fn undo(&mut self, b: u8) -> u8 {
        let p = b ^ self.stream();
        self.add(p);
        p
    }

    #[cfg(test)]
    fn apply(&mut self, p: u8) -> u8 {
        let b = p ^ self.stream();
        self.add(p);
        b
    }
}

enum How {
    Open,
    Old(Keys),
    Aes(Counter, Seal),
}

/// Reads what may be locked.
struct Unlocked<R> {
    from: R,
    how: How,
}

impl<R: Read> Read for Unlocked<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.from.read(buf)?;
        let data = &mut buf[..n];
        match &mut self.how {
            How::Open => {}
            How::Old(k) => data.iter_mut().for_each(|b| *b = k.undo(*b)),
            How::Aes(c, s) => {
                let r = s.add(data).and_then(|()| c.apply(data));
                r.map_err(|e| Error::other(e.message()))?;
            }
        }
        Ok(n)
    }
}

/// Unpacks one thing; `out` gets it in pieces.
pub fn unpack(
    f: &mut File,
    d: &Directory,
    r: &Raw,
    password: Option<&str>,
    out: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> std::result::Result<(), Fail> {
    if !r.known() {
        return Err(Fail::Unknown);
    }
    let (at, _) = d.data(f, r)?;
    f.seek(SeekFrom::Start(at))?;
    let mut left = r.packed;
    let mut method = r.method;
    let mut check = true;
    let mut how = How::Open;
    if r.locked() {
        let Some(password) = password else {
            return Err(Fail::Password);
        };
        let bad = |e: crow_win32::Error| Fail::Other(e.message());
        match r.aes() {
            Some((strength @ 1..=3, inner, version)) if r.method == 99 => {
                let key = 8 * (usize::from(strength) + 1);
                let mut salt = vec![0; key / 2 + 2];
                f.read_exact(&mut salt).map_err(|_| damaged())?;
                let verify = salt.split_off(key / 2);
                let mut all = vec![0; 2 * key + 2];
                key_of(password.as_bytes(), &salt, 1000, &mut all).map_err(bad)?;
                if all[2 * key..] != verify[..] {
                    return Err(Fail::Password);
                }
                let c = Counter::new(&all[..key]).map_err(bad)?;
                let s = Seal::new(&all[key..2 * key]).map_err(bad)?;
                how = How::Aes(c, s);
                left = left.checked_sub(key as u64 / 2 + 12).ok_or_else(damaged)?;
                (method, check) = (inner, version != 2);
            }
            None if r.method != 99 => {
                let mut k = Keys::new(password.as_bytes());
                let mut head = [0; 12];
                f.read_exact(&mut head).map_err(|_| damaged())?;
                let last = head.map(|b| k.undo(b))[11];
                let right = match r.flags & AFTER {
                    0 => (r.crc >> 24) as u8,
                    _ => (r.time >> 8) as u8,
                };
                if last != right {
                    return Err(Fail::Password);
                }
                how = How::Old(k);
                left = left.checked_sub(12).ok_or_else(damaged)?;
            }
            _ => return Err(Fail::Unknown),
        }
    }
    let locked = r.locked();
    let mut from = Unlocked {
        from: BufReader::with_capacity(256 << 10, (&mut *f).take(left)),
        how,
    };
    let (mut crc, mut n) = (0, 0u64);
    let mut take = |p: &[u8]| {
        n += p.len() as u64;
        if n > r.size {
            return Err(damaged()); // more than it said there is
        }
        crc = crc32(crc, p);
        out(p)
    };
    let went = if method == 0 {
        let mut buf = vec![0; 256 << 10];
        loop {
            match from.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    if let Err(e) = take(&buf[..n]) {
                        break Err(e);
                    }
                }
                Err(e) => break Err(e),
            }
        }
    } else {
        inflate(&mut from, &mut take).map(drop)
    };
    match went {
        // One wrong password in 256 looks right at first.
        Err(e) if locked && e.kind() == ErrorKind::InvalidData => return Err(Fail::Password),
        Err(e) => return Err(e.into()),
        Ok(()) => {}
    }
    if let How::Aes(..) = from.how {
        std::io::copy(&mut from, &mut std::io::sink())?;
        if let How::Aes(_, seal) = from.how {
            let mut said = [0; 10];
            f.seek(SeekFrom::Start(at + r.packed - 10))?;
            f.read_exact(&mut said).map_err(|_| damaged())?;
            let made = seal.finish().map_err(|e| Fail::Other(e.message()))?;
            if made[..10] != said {
                return Err(damaged().into());
            }
        }
    }
    if n != r.size || check && crc != r.crc {
        return Err(match locked {
            true => Fail::Password,
            false => damaged().into(),
        });
    }
    Ok(())
}

// --- Writing --------------------------------------------------------------------------------

/// Files that are packed already.
const PACKED: &[&str] = &[
    "zip", "7z", "rar", "gz", "bz2", "xz", "zst", "cab", "jpg", "jpeg", "png", "gif", "webp",
    "heic", "avif", "mp3", "m4a", "aac", "ogg", "opus", "flac", "wma", "mp4", "m4v", "mkv", "mov",
    "avi", "webm", "wmv", "docx", "xlsx", "pptx", "odt", "epub", "jar", "apk", "nupkg", "msix",
    "woff", "woff2",
];

pub struct Writer {
    f: BufWriter<File>,
    at: u64,
    all: Vec<Raw>,
}

/// Local time as ZIP files have it.
fn dos_time(t: u64) -> (u16, u16) {
    match clock::from_file_time(t) {
        Some(t) if (1980..2108).contains(&t.year()) => (
            t.hour() << 11 | t.minute() << 5 | (t.second() / 2),
            (t.year() - 1980) << 9 | t.month() << 5 | t.day(),
        ),
        _ => (0, 0x21),
    }
}

/// The field with the exact time.
fn exact_time(t: u64) -> Vec<u8> {
    let unix = (t as i64 - UNIX as i64) / 10_000_000;
    let mut out = vec![0x55, 0x54, 5, 0, 1];
    out.extend((unix as i32).to_le_bytes());
    out
}

impl Writer {
    pub fn new(f: File) -> Self {
        Self {
            f: BufWriter::with_capacity(1 << 20, f),
            at: 0,
            all: Vec::new(),
        }
    }

    fn put(&mut self, b: &[u8]) -> Result<()> {
        self.at += b.len() as u64;
        self.f.write_all(b)
    }

    /// The part before the data; `big` leaves room for sizes of more than 4 GB.
    fn header(&mut self, r: &Raw, extra: &[u8], big: bool) -> Result<()> {
        let mut x = Vec::new();
        if big {
            x.extend([1, 0, 16, 0]);
            x.extend(r.size.to_le_bytes());
            x.extend(r.packed.to_le_bytes());
        }
        x.extend(extra);
        let small = |v: u64| if big { BIG as u32 } else { v as u32 };
        let mut h = b"PK\x03\x04".to_vec();
        for v in [if big { 45 } else { 20 }, r.flags, r.method, r.time, r.date] {
            h.extend(v.to_le_bytes());
        }
        for v in [r.crc, small(r.packed), small(r.size)] {
            h.extend(v.to_le_bytes());
        }
        for v in [r.name.len() as u16, x.len() as u16] {
            h.extend(v.to_le_bytes());
        }
        h.extend(&r.name);
        h.extend(&x);
        self.put(&h)
    }

    /// Takes over something from another ZIP file as it is, maybe under another name ("/"
    /// between folders).
    pub fn keep(
        &mut self,
        f: &mut File,
        d: &Directory,
        r: &Raw,
        name: Option<&str>,
        on: &mut On<'_>,
    ) -> std::result::Result<(), Fail> {
        let (at, extra) = d.data(f, r)?;
        let mut r = r.clone();
        let mut drop = vec![1];
        if let Some(n) = name {
            r.name = n.as_bytes().to_vec();
            r.flags |= UTF8;
            drop.push(0x7075);
        }
        // Of something locked, that says what its password is checked against.
        if !r.locked() {
            r.flags &= !AFTER;
        }
        r.extra = without(&r.extra, &drop);
        let big = r.size >= BIG || r.packed >= BIG;
        let offset = self.at;
        self.header(&r, &without(&extra, &drop), big)?;
        f.seek(SeekFrom::Start(at))?;
        let mut left = r.packed;
        let mut buf = vec![0; (1 << 20).min(left as usize + 1)];
        while left > 0 {
            let n = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            f.read_exact(&mut buf[..n]).map_err(|_| damaged())?;
            self.put(&buf[..n])?;
            left -= n as u64;
            if !on(n as u64, Path::new("")) {
                return Err(Fail::Stopped);
            }
        }
        if r.flags & AFTER != 0 {
            let mut x = b"PK\x07\x08".to_vec();
            x.extend(r.crc.to_le_bytes());
            for v in [r.packed, r.size] {
                match big {
                    true => x.extend(v.to_le_bytes()),
                    false => x.extend((v as u32).to_le_bytes()),
                }
            }
            self.put(&x)?;
        }
        r.offset = offset;
        self.all.push(r);
        Ok(())
    }

    fn fresh(&self, name: &str, t: u64) -> Raw {
        let (time, date) = dos_time(t);
        Raw {
            made: 20,
            flags: if name.is_ascii() { 0 } else { UTF8 },
            time,
            date,
            name: name.as_bytes().to_vec(),
            extra: exact_time(t),
            offset: self.at,
            ..Default::default()
        }
    }

    /// Adds a folder ("a/b/").
    pub fn folder(&mut self, name: &str, modified: u64) -> Result<()> {
        let mut r = self.fresh(name, modified);
        r.attrs = 0x10;
        let extra = r.extra.clone();
        self.header(&r, &extra, false)?;
        self.all.push(r);
        Ok(())
    }

    /// Adds a file under a name ("a/b.txt").
    pub fn file(
        &mut self,
        path: &Path,
        name: &str,
        on: &mut On<'_>,
    ) -> std::result::Result<(), Fail> {
        use std::os::windows::fs::MetadataExt;
        const CHUNK: usize = 1 << 20;
        let mut f = File::open(crow_win32::fileinfo::long(path))?;
        let m = f.metadata()?;
        let mut r = self.fresh(name, m.last_write_time());
        r.attrs = m.file_attributes() & 0x27;
        let big = m.len() > 0xF000_0000;
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
        r.method = match ext {
            Some(e) if PACKED.contains(&e.as_str()) => 0,
            _ => 8,
        };
        let extra = r.extra.clone();
        self.header(&r, &extra, big)?;
        let begin = self.at;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let mut buf: Vec<u8> = Vec::new();
        let mut first = true;
        loop {
            // What may be referred to stays.
            buf.drain(..buf.len().saturating_sub(WINDOW));
            let start = buf.len();
            let want = CHUNK * threads;
            (&mut f).take(want as u64).read_to_end(&mut buf)?;
            let n = buf.len() - start;
            let last = n < want;
            r.crc = crc32(r.crc, &buf[start..]);
            r.size += n as u64;
            if n == 0 && first {
                r.method = 0;
            }
            if r.method == 8 {
                let parts: Vec<usize> = (start..buf.len().max(start + 1)).step_by(CHUNK).collect();
                let made: Vec<Vec<u8>> = std::thread::scope(|s| {
                    let buf = &buf;
                    let all: Vec<_> = parts
                        .iter()
                        .map(|&at| {
                            let end = (at + CHUNK).min(buf.len());
                            let last = last && end == buf.len();
                            let pack = move || deflate(&buf[..end], at, last);
                            // One thread is here already.
                            match parts.len() {
                                1 => Err(pack()),
                                _ => Ok(s.spawn(pack)),
                            }
                        })
                        .collect();
                    all.into_iter()
                        .map(|t| match t {
                            Ok(t) => t.join().unwrap_or_default(),
                            Err(done) => done,
                        })
                        .collect()
                });
                let total: usize = made.iter().map(Vec::len).sum();
                if first && total >= n - n / 50 {
                    r.method = 0; // it doesn't get smaller
                } else {
                    for p in &made {
                        self.put(p)?;
                    }
                }
            }
            if r.method == 0 {
                self.put(&buf[start..])?;
            }
            first = false;
            if !on(n as u64, path) {
                return Err(Fail::Stopped);
            }
            if last {
                break;
            }
        }
        r.packed = self.at - begin;
        if !big && (r.packed >= BIG || r.size >= BIG) {
            return Err(Fail::Other("The file changed meanwhile".into()));
        }
        // What was not known before.
        let end = self.at;
        self.f.seek(SeekFrom::Start(r.offset))?;
        self.header(&r, &extra, big)?;
        self.f.seek(SeekFrom::Start(end))?;
        self.at = end;
        self.all.push(r);
        Ok(())
    }

    /// Writes the directory. `d` is the one of the file this one replaces.
    pub fn finish(mut self, d: Option<&Directory>) -> Result<()> {
        let begin = self.at;
        for r in std::mem::take(&mut self.all) {
            let mut x = Vec::new();
            for v in [r.size, r.packed, r.offset] {
                if v >= BIG {
                    x.extend(v.to_le_bytes());
                }
            }
            let wide = !x.is_empty();
            let mut extra = Vec::new();
            if wide {
                extra.extend([1, 0, x.len() as u8, 0]);
                extra.extend(x);
            }
            extra.extend(without(&r.extra, &[1]));
            let need = if wide { 45u16 } else { 20 };
            let mut h = b"PK\x01\x02".to_vec();
            for v in [r.made, need, r.flags, r.method, r.time, r.date] {
                h.extend(v.to_le_bytes());
            }
            h.extend(r.crc.to_le_bytes());
            for v in [r.packed, r.size] {
                h.extend((v.min(BIG) as u32).to_le_bytes());
            }
            for v in [
                r.name.len() as u16,
                extra.len() as u16,
                r.comment.len() as u16,
                0,
                r.inner,
            ] {
                h.extend(v.to_le_bytes());
            }
            h.extend(r.attrs.to_le_bytes());
            h.extend((r.offset.min(BIG) as u32).to_le_bytes());
            h.extend(&r.name);
            h.extend(&extra);
            h.extend(&r.comment);
            self.put(&h)?;
            self.all.push(Raw::default());
        }
        let count = self.all.len() as u64;
        let (size, stop) = (self.at - begin, self.at);
        if count >= 0xFFFF || size >= BIG || begin >= BIG {
            let mut h = b"PK\x06\x06".to_vec();
            h.extend(44u64.to_le_bytes());
            h.extend([45, 0, 45, 0]);
            h.extend([0; 8]);
            for v in [count, count, size, begin] {
                h.extend(v.to_le_bytes());
            }
            h.extend(b"PK\x06\x07\0\0\0\0");
            h.extend(stop.to_le_bytes());
            h.extend(1u32.to_le_bytes());
            self.put(&h)?;
        }
        let comment = d.map(|d| d.comment.clone()).unwrap_or_default();
        let mut h = b"PK\x05\x06\0\0\0\0".to_vec();
        for _ in 0..2 {
            h.extend((count.min(0xFFFF) as u16).to_le_bytes());
        }
        for v in [size, begin] {
            h.extend((v.min(BIG) as u32).to_le_bytes());
        }
        h.extend((comment.len() as u16).to_le_bytes());
        h.extend(comment);
        self.put(&h)?;
        let f = self.f.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()
    }
}

/// An error that says the user stopped it, for what takes errors only.
pub fn stop() -> Error {
    Error::other(stopped())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(dir: &Path) -> (std::path::PathBuf, Vec<u8>) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let text: Vec<u8> = (0..400_000u32)
            .flat_map(|i| format!("{} ", i % 1000).into_bytes())
            .collect();
        std::fs::write(dir.join("a.txt"), &text).unwrap();
        std::fs::write(dir.join("empty"), b"").unwrap();
        let zip = dir.join("x.zip");
        let mut w = Writer::new(File::create(&zip).unwrap());
        let mut on = |_: u64, _: &Path| true;
        w.folder("日本/", 133_000_000_000_000_000).unwrap();
        w.file(&dir.join("a.txt"), "日本/ä.txt", &mut on).unwrap();
        w.file(&dir.join("empty"), "empty", &mut on).unwrap();
        w.file(&dir.join("a.txt"), "a.zip", &mut on).unwrap();
        w.finish(None).unwrap();
        (zip, text)
    }

    fn all_of(zip: &Path, d: &Directory, i: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut f = File::open(zip).unwrap();
        unpack(&mut f, d, &d.all[i], None, &mut |p| {
            out.extend_from_slice(p);
            Ok(())
        })
        .unwrap();
        out
    }

    #[test]
    fn what_is_written_can_be_read() {
        let dir = std::env::temp_dir().join(format!("crow-zipfile-{}", std::process::id()));
        let (zip, text) = made(&dir);
        let d = Directory::read(&mut File::open(&zip).unwrap()).unwrap();
        let names: Vec<String> = d.all.iter().map(Raw::name).collect();
        assert_eq!(names, ["日本/", "日本/ä.txt", "empty", "a.zip"]);
        assert!(d.all[0].is_dir() && !d.all[1].is_dir());
        assert!(d.all[1].packed < d.all[1].size / 2);
        assert_eq!(all_of(&zip, &d, 1), text);
        assert_eq!(all_of(&zip, &d, 2), b"");
        assert_eq!(all_of(&zip, &d, 3), text);
        let m = std::fs::metadata(dir.join("a.txt")).unwrap();
        use std::os::windows::fs::MetadataExt;
        let off = m.last_write_time().abs_diff(d.all[1].modified().unwrap());
        assert!(off < 20_000_000);
        // Windows' own tar reads it too.
        let o = std::process::Command::new(crow_win32::elevated::system32("tar.exe"))
            .arg("-tf")
            .arg(&zip)
            .output()
            .unwrap();
        assert!(o.status.success());
        assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 4);
        let o = std::process::Command::new(crow_win32::elevated::system32("tar.exe"))
            .arg("-xOf")
            .arg(&zip)
            .arg("*.txt")
            .output()
            .unwrap();
        assert!(o.status.success() && o.stdout == text);

        // Written again with something left out and something renamed.
        let new = dir.join("y.zip");
        let mut w = Writer::new(File::create(&new).unwrap());
        let mut f = File::open(&zip).unwrap();
        let mut on = |_: u64, _: &Path| true;
        w.keep(&mut f, &d, &d.all[1], Some("b.txt"), &mut on)
            .unwrap();
        w.keep(&mut f, &d, &d.all[3], None, &mut on).unwrap();
        w.finish(Some(&d)).unwrap();
        let d = Directory::read(&mut File::open(&new).unwrap()).unwrap();
        let names: Vec<String> = d.all.iter().map(Raw::name).collect();
        assert_eq!(names, ["b.txt", "a.zip"]);
        assert_eq!(all_of(&new, &d, 0), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checksums() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"12345"), b"6789"), 0xCBF4_3926);
    }

    /// An archive with a password, made the old way.
    #[test]
    fn the_old_encryption() {
        let dir = std::env::temp_dir().join(format!("crow-ziplock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut k = Keys::new(b"secret");
        let crc = crc32(0, b"hello");
        let mut plain = [3u8; 17];
        plain[11] = (crc >> 24) as u8;
        plain[12..].copy_from_slice(b"hello");
        let data: Vec<u8> = plain.iter().map(|b| k.apply(*b)).collect();
        let zip = dir.join("x.zip");
        let mut w = Writer::new(File::create(&zip).unwrap());
        let mut r = w.fresh("a.txt", 133_000_000_000_000_000);
        (r.flags, r.crc, r.size, r.packed) = (LOCKED, crc, 5, 17);
        w.header(&r, &[], false).unwrap();
        w.put(&data).unwrap();
        w.all.push(r);
        w.finish(None).unwrap();
        let mut f = File::open(&zip).unwrap();
        let d = Directory::read(&mut f).unwrap();
        let mut got = Vec::new();
        let mut open = |p: Option<&str>| {
            got.clear();
            let r = unpack(&mut f, &d, &d.all[0], p, &mut |p| {
                got.extend_from_slice(p);
                Ok(())
            });
            (r, got.clone())
        };
        assert!(matches!(open(None).0, Err(Fail::Password)));
        assert!(matches!(open(Some("wrong")).0, Err(Fail::Password)));
        let (r, got) = open(Some("secret"));
        assert!(r.is_ok());
        assert_eq!(got, b"hello");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_no_archive_is_an_error() {
        let p = std::env::temp_dir().join(format!("crow-nozip-{}", std::process::id()));
        for text in [
            &b""[..],
            b"hello",
            &[0; 100],
            b"PK\x05\x06 and so on, and on, and on",
        ] {
            std::fs::write(&p, text).unwrap();
            let _ = Directory::read(&mut File::open(&p).unwrap());
        }
        std::fs::write(&p, b"nothing").unwrap();
        assert!(Directory::read(&mut File::open(&p).unwrap()).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
