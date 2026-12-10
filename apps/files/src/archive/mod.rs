//! Archives, shown as folders: "C:\a.zip\sub" is the folder "sub" in "C:\a.zip". ZIP files
//! are read and written here ([`zip`]); all other kinds are read by Windows' own tar.exe
//! ([`tar`]).
//!
//! Nothing that is unpacked ever lands outside the folder it is to go to: names are taken
//! apart and cleaned ([`clean`]) before they are used for anything.

pub mod deflate;
pub mod inflate;
pub mod tar;
pub mod zip;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crow_win32::fileinfo::long;

use crate::listing::Entry;

/// The kinds that are shown as folders. `iso` becomes a drive instead, unless asked.
const KINDS: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "tgz", "taz", "bz2", "tbz", "tbz2", "xz", "txz", "zst",
    "tzst", "cab", "cpio", "nupkg", "jar", "cbz", "cbr", "lzh", "lha", "xar", "iso", "vsix", "apk",
    "deb", "rpm",
];

/// Why something could not be done.
#[derive(Debug)]
pub enum Fail {
    /// It needs a password, or the one given is wrong.
    Password,
    /// The user stopped it.
    Stopped,
    /// A kind of packing that is not known here.
    Unknown,
    Other(String),
}

impl Fail {
    pub fn words(&self) -> String {
        match self {
            Fail::Password => "It has a password".into(),
            Fail::Stopped => "Stopped".into(),
            Fail::Unknown => "It is packed in a way that isn't known here".into(),
            Fail::Other(s) => s.clone(),
        }
    }
}

#[derive(Debug)]
struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped")
    }
}

impl std::error::Error for Stopped {}

/// What an error holds that means [`Fail::Stopped`].
fn stopped() -> impl std::error::Error + Send + Sync {
    Stopped
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        match e.get_ref() {
            Some(x) if x.is::<Stopped>() => Fail::Stopped,
            _ => Fail::Other(e.to_string()),
        }
    }
}

/// Hears how many more bytes are done, and of what. False: stop.
pub type On<'a> = dyn FnMut(u64, &Path) -> bool + 'a;

/// Whether a file is called like an archive.
pub fn is_archive(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    ext.is_some_and(|e| KINDS.contains(&e.as_str()))
}

/// Whether things can be added to it and taken out.
pub fn can_change(file: &Path) -> bool {
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase());
    ext.is_some_and(|e| matches!(e.as_str(), "zip" | "cbz"))
}

/// The archive a path leads into, and the rest of the path in it (empty: all of it).
pub fn split(p: &Path) -> Option<(PathBuf, String)> {
    let mut file = PathBuf::new();
    let mut parts = p.components();
    while let Some(c) = parts.next() {
        file.push(c);
        if is_archive(&file) && file.is_file() {
            let rest = parts.as_path().to_string_lossy().replace('/', "\\");
            return Some((file, rest));
        }
    }
    None
}

/// Whether a path is an archive or in one.
pub fn inside(p: &Path) -> bool {
    split(p).is_some()
}

/// A name in an archive as a path below a folder, or `None` when it is not one: "../x", an
/// empty one. What Windows doesn't allow in a name becomes "_". (Pure; unit tested.)
pub fn clean(name: &str) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, part) in name.split(['/', '\\']).enumerate() {
        match part {
            "" | "." => continue,
            ".." => return None,
            // "C:\x": the drive means nothing here.
            p if i == 0 && p.len() == 2 && p.ends_with(':') => continue,
            _ => {}
        }
        let mut s: String = part
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
                c if (c as u32) < 32 || c == '\u{7F}' => '_',
                c => c,
            })
            .collect();
        // Windows leaves these out, so "a." would be "a".
        let end = s.trim_end_matches([' ', '.']).len();
        if end < s.len() {
            s = format!("{}{}", &s[..end], "_".repeat(s[end..].chars().count()));
        }
        if crate::fileops::bad_name(&s).is_some() {
            s = format!("_{s}");
        }
        // As long as a name can be.
        while s.encode_utf16().count() > 240 {
            s.pop();
        }
        out.push(s);
    }
    (!out.is_empty()).then(|| out.join("\\"))
}

/// One thing in an archive.
#[derive(Clone, Debug)]
pub struct Item {
    /// "sub\file.txt": where it would be.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub locked: bool,
    /// Its place in the ZIP file's directory.
    at: usize,
}

#[derive(Debug)]
enum Kind {
    Zip(zip::Directory),
    /// One file, packed ("a.txt.gz").
    Gz,
    Tar,
}

/// What is in an archive.
#[derive(Debug)]
pub struct Index {
    pub file: PathBuf,
    stamp: Option<(u64, std::time::SystemTime)>,
    kind: Kind,
    pub items: Vec<Item>,
}

fn stamp(file: &Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(long(file)).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Whether a file begins like a ZIP file (there are many by other names).
fn is_zip(file: &Path) -> bool {
    use std::io::Read;
    let mut b = [0; 4];
    File::open(long(file)).is_ok_and(|mut f| f.read_exact(&mut b).is_ok())
        && (b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06"))
}

/// What is packed in a file made by gzip, unless that is an archive: name, size, changed.
fn gz(file: &Path) -> Option<(String, u64, Option<u64>)> {
    use std::io::{Read, Seek, SeekFrom};
    let name = file.file_name()?.to_string_lossy().into_owned();
    let lower = name.to_lowercase();
    if !lower.ends_with(".gz") || lower.ends_with(".tar.gz") {
        return None;
    }
    let mut f = File::open(long(file)).ok()?;
    let t = gz_head(&mut f)?;
    if tar::own(file).is_some() {
        return None;
    }
    f.seek(SeekFrom::End(-4)).ok()?;
    let mut n = [0; 4];
    f.read_exact(&mut n).ok()?;
    let stem = clean(name[..name.len() - 3].trim())?;
    let t = Some(t).filter(|t| *t > 0);
    Some((stem, u64::from(u32::from_le_bytes(n)), t))
}

/// Unpacks such a file, which may be of several parts, one after the other.
fn gunzip(f: &mut File, out: &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let damaged = || std::io::Error::new(std::io::ErrorKind::InvalidData, "The archive is damaged");
    gz_head(f).ok_or_else(damaged)?;
    loop {
        let (mut crc, mut n) = (0, 0u64);
        let (_, left) = inflate::inflate_some(f, &mut |p| {
            crc = zip::crc32(crc, p);
            n += p.len() as u64;
            out(p)
        })?;
        f.seek(SeekFrom::Current(-(left as i64)))?;
        // What it should have been.
        let mut end = [0; 8];
        f.read_exact(&mut end).map_err(|_| damaged())?;
        let [a, b, c, d, rest @ ..] = end;
        if u32::from_le_bytes([a, b, c, d]) != crc || u32::from_le_bytes(rest) != n as u32 {
            return Err(damaged());
        }
        if gz_head(f).is_none() {
            return Ok(());
        }
    }
}

/// Reads the beginning of such a file, or of a part of one: when what is in it was changed
/// (0: it doesn't say).
fn gz_head(f: &mut File) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let start = f.stream_position().ok()?;
    let mut b = vec![0; 64 << 10];
    let n = f.read(&mut b).ok()?;
    b.truncate(n);
    if !b.starts_with(&[0x1F, 0x8B, 8]) || n < 18 {
        return None;
    }
    let t = u64::from(u32::from_le_bytes([b[4], b[5], b[6], b[7]]));
    let mut at = 10;
    if b[3] & 4 != 0 {
        at += 2 + usize::from(u16::from_le_bytes([b[10], b[11]]));
    }
    for flag in [8, 16] {
        if b[3] & flag != 0 {
            at += b.get(at..)?.iter().position(|b| *b == 0)? + 1;
        }
    }
    if b[3] & 2 != 0 {
        at += 2;
    }
    f.seek(SeekFrom::Start(start + at as u64)).ok()?;
    Some(match t {
        0 => 0,
        t => (t + 11_644_473_600) * 10_000_000,
    })
}

impl Index {
    /// Whether reading it takes no time worth mentioning.
    pub fn quick(file: &Path) -> bool {
        is_zip(file) || gz(file).is_some()
    }

    /// Reads what is in an archive.
    pub fn read(file: &Path) -> Result<Self, Fail> {
        let stamp = stamp(file);
        let make = |kind, items| Self {
            file: file.to_path_buf(),
            stamp,
            kind,
            items,
        };
        if is_zip(file) {
            let d = zip::Directory::read(&mut File::open(long(file))?)?;
            let items = d.all.iter().enumerate().filter_map(|(at, r)| {
                Some(Item {
                    path: clean(&r.name())?,
                    is_dir: r.is_dir(),
                    size: r.size,
                    modified: r.modified(),
                    locked: r.locked(),
                    at,
                })
            });
            let items = items.collect();
            return Ok(make(Kind::Zip(d), items));
        }
        if let Some((path, size, modified)) = gz(file) {
            let one = Item {
                path,
                is_dir: false,
                size,
                modified,
                locked: false,
                at: 0,
            };
            return Ok(make(Kind::Gz, vec![one]));
        }
        // The quick list, unless names in it got lost.
        let own = tar::own(file).is_some();
        let mut heads = match own {
            true => Vec::new(),
            false => tar::list(file)?,
        };
        if own || heads.iter().any(|h| h.name.contains(['?', '\u{FFFD}'])) {
            heads.clear();
            let mut each = |h: &tar::Head| {
                heads.push(h.clone());
                Ok(tar::Go::Skip)
            };
            tar::walk(file, &mut each, &mut |_| true)?;
        }
        let items = heads.iter().filter(|h| h.what != tar::What::Other);
        let items = items.filter_map(|h| {
            Some(Item {
                path: clean(&h.name)?,
                is_dir: h.what == tar::What::Folder,
                size: h.size,
                modified: h.modified,
                locked: false,
                at: 0,
            })
        });
        let items = items.collect();
        Ok(make(Kind::Tar, items))
    }

    /// The archive is as it was when this was read.
    pub fn current(&self) -> bool {
        self.stamp.is_some() && stamp(&self.file) == self.stamp
    }

    fn entry(&self, path: &str, name: &str, is_dir: bool, item: Option<&Item>) -> Entry {
        Entry {
            name: name.into(),
            path: self.file.join(path),
            is_dir,
            size: item.filter(|_| !is_dir).map(|i| i.size),
            modified: item.and_then(|i| i.modified),
            ..Default::default()
        }
    }

    /// What is in a folder of it (empty: the archive itself); `None` when there is no such
    /// folder.
    pub fn list(&self, inner: &str) -> Option<Vec<Entry>> {
        let mut out: Vec<Entry> = Vec::new();
        // By name, in any case: a folder may be told of by itself, or only by what is in it.
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut there = inner.is_empty();
        for i in &self.items {
            let Some(rest) = below(&i.path, inner) else {
                there |= i.is_dir && same(&i.path, inner);
                continue;
            };
            there = true;
            let (name, is_dir) = match rest.split_once('\\') {
                Some((name, _)) => (name, true),
                None => (rest, i.is_dir),
            };
            let own = (name.len() == rest.len()).then_some(i);
            let path = &i.path[..i.path.len() - rest.len() + name.len()];
            let e = self.entry(path, name, is_dir, own);
            match seen.entry(name.to_lowercase()) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(out.len());
                    out.push(e);
                }
                // The one that knows more.
                std::collections::hash_map::Entry::Occupied(o) if own.is_some() => {
                    let was_dir = out[*o.get()].is_dir;
                    out[*o.get()] = e;
                    out[*o.get()].is_dir |= was_dir;
                }
                _ => {}
            }
        }
        there.then_some(out)
    }

    /// Everything below a folder that is looked for.
    pub fn find(&self, inner: &str, what: &crate::query::Query, most: usize) -> Vec<Entry> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for i in &self.items {
            let Some(rest) = below(&i.path, inner) else {
                continue;
            };
            // The folders on the way there may not be told of by themselves.
            let mut end = i.path.len() - rest.len();
            for part in rest.split('\\') {
                end += part.len();
                let path = &i.path[..end];
                let own = end == i.path.len();
                end += 1;
                let item = own.then_some(i);
                let e = self.entry(path, part, !own || i.is_dir, item);
                if what.finds(&e) && seen.insert(path.to_lowercase()) {
                    out.push(e);
                    if out.len() >= most {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// What is asked for: the things themselves and all that is in them. Nothing asked for:
    /// everything.
    fn wanted<'a>(&'a self, want: &'a [String]) -> impl Iterator<Item = &'a Item> {
        self.items.iter().filter(move |i| is_wanted(&i.path, want))
    }

    /// How many files there are in what is asked for, and how big they are.
    pub fn amount(&self, want: &[String]) -> (u64, u64) {
        self.wanted(want)
            .filter(|i| !i.is_dir)
            // (It may say anything.)
            .fold((0, 0u64), |(n, b), i| (n + 1, b.saturating_add(i.size)))
    }

    /// Whether what is asked for needs a password.
    pub fn locked(&self, want: &[String]) -> bool {
        self.wanted(want).any(|i| i.locked)
    }

    /// Where the archive is from, when that isn't trusted (the internet): what is unpacked is
    /// from there as well, so that Windows asks before it runs any of it.
    fn zone(&self) -> Option<u32> {
        crow_win32::fileinfo::zone(&long(&self.file))
    }

    /// Unpacks `want` (see [`wanted`](Self::wanted)) into the folder `to`, which is ours and
    /// empty; `base` is the folder in the archive they are in, which is left out. Says what
    /// was left behind: links, and names that are none.
    pub fn unpack(
        &self,
        want: &[String],
        base: &str,
        to: &Path,
        password: Option<&str>,
        on: &mut On<'_>,
    ) -> Result<u64, Fail> {
        let to = long(to);
        match &self.kind {
            Kind::Zip(d) if self.wanted(want).all(|i| i.is_dir || d.all[i.at].known()) => {
                self.unpack_zip(d, want, base, &to, password, on)
            }
            Kind::Zip(_) if self.locked(want) => Err(Fail::Unknown),
            Kind::Gz => self.unpack_gz(&to, on),
            _ => self.unpack_tar(want, base, &to, on),
        }
    }

    fn unpack_zip(
        &self,
        d: &zip::Directory,
        want: &[String],
        base: &str,
        to: &Path,
        password: Option<&str>,
        on: &mut On<'_>,
    ) -> Result<u64, Fail> {
        let mut f = File::open(long(&self.file))?;
        let mut left = 0;
        let mut names = Names::default();
        let zone = self.zone();
        for i in self.wanted(want) {
            let Some(rest) = below(&i.path, base) else {
                continue;
            };
            let r = &d.all[i.at];
            if i.is_dir {
                std::fs::create_dir_all(to.join(rest))?;
                continue;
            }
            if r.is_link() {
                left += 1;
                continue;
            }
            let shown = Path::new(&i.path);
            let mut out = Out::new(&to.join(names.take(rest)), i.modified, zone)?;
            let went = zip::unpack(&mut f, d, r, password, &mut |p| {
                out.write_all(p)?;
                match on(p.len() as u64, shown) {
                    true => Ok(()),
                    false => Err(zip::stop()),
                }
            });
            went.map_err(|e| about(e, &i.path))?;
            out.done()?;
            if !on(0, shown) {
                return Err(Fail::Stopped);
            }
        }
        Ok(left)
    }

    fn unpack_gz(&self, to: &Path, on: &mut On<'_>) -> Result<u64, Fail> {
        let mut f = File::open(long(&self.file))?;
        let damaged = || Fail::Other("The archive is damaged".into());
        let i = self.items.first().ok_or_else(damaged)?;
        let mut out = Out::new(&to.join(&i.path), i.modified, self.zone())?;
        gunzip(&mut f, &mut |p| {
            out.write_all(p)?;
            match on(p.len() as u64, Path::new(&i.path)) {
                true => Ok(()),
                false => Err(zip::stop()),
            }
        })?;
        out.done()?;
        Ok(0)
    }

    fn unpack_tar(
        &self,
        want: &[String],
        base: &str,
        to: &Path,
        on: &mut On<'_>,
    ) -> Result<u64, Fail> {
        let now = std::cell::RefCell::new(PathBuf::new());
        let mut left = 0;
        let mut found = want.is_empty();
        let mut names = Names::default();
        let zone = self.zone();
        // What is the same as a file before it is copied from there, at the end.
        let mut same = Vec::new();
        let mut each = |h: &tar::Head| -> Result<tar::Go<'static>, Fail> {
            let Some(path) = clean(&h.name) else {
                left += 1;
                return Ok(tar::Go::Skip);
            };
            if !is_wanted(&path, want) {
                return Ok(tar::Go::Skip);
            }
            found = true;
            let Some(rest) = below(&path, base) else {
                return Ok(tar::Go::Skip);
            };
            *now.borrow_mut() = PathBuf::from(&path);
            let place = to.join(rest);
            match h.what {
                tar::What::Folder => std::fs::create_dir_all(&place)?,
                tar::What::File => {
                    // Two may have become one, where their names got lost.
                    let mut place = to.join(names.take(rest));
                    let mut n = 2;
                    while h.name.contains('?') && place.exists() {
                        let name = crate::fileops::file_name(Path::new(rest));
                        place.set_file_name(format!("({n}) {name}"));
                        n += 1;
                    }
                    let out = Out::new(&place, h.modified, zone)?;
                    return Ok(tar::Go::To(Box::new(out)));
                }
                tar::What::Same => match clean(&h.same).as_deref().and_then(|s| below(s, base)) {
                    Some(s) => same.push((to.join(s), place)),
                    None => left += 1,
                },
                tar::What::Other => left += 1,
            }
            Ok(tar::Go::Skip)
        };
        tar::walk(&self.file, &mut each, &mut |n| on(n, &now.borrow()))?;
        for (from, to) in same {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            if std::fs::copy(from, to).is_err() {
                left += 1;
            }
        }
        if !found {
            return Err(Fail::Other(
                "That isn't found in the archive any more. Extract all of it instead.".into(),
            ));
        }
        Ok(left)
    }

    /// Writes the archive again as `to`: without what `out` says, with other names for what
    /// `renamed` (old and new path) says, and with files and folders added to the folder
    /// `inner` under the names given.
    pub fn rewrite(
        &self,
        to: File,
        out: &dyn Fn(&str) -> bool,
        renamed: Option<(&str, &str)>,
        add: &[(PathBuf, String)],
        on: &mut On<'_>,
    ) -> Result<(), Fail> {
        let Kind::Zip(d) = &self.kind else {
            return Err(Fail::Other("Only ZIP files can be changed".into()));
        };
        if !d.whole {
            // What can't be read of it would be lost.
            return Err(Fail::Other(
                "The archive is damaged: it is left as it is".into(),
            ));
        }
        let mut f = File::open(long(&self.file))?;
        let mut w = zip::Writer::new(to);
        let known: HashMap<usize, &Item> = self.items.iter().map(|i| (i.at, i)).collect();
        for (at, r) in d.all.iter().enumerate() {
            let item = known.get(&at);
            if item.is_some_and(|i| out(&i.path)) {
                continue;
            }
            let name = item.zip(renamed).and_then(|(i, (from, to))| {
                let rest = match below(&i.path, from) {
                    Some(rest) => format!("\\{rest}"),
                    None if same(&i.path, from) => String::new(),
                    None => return None,
                };
                let end = if i.is_dir { "/" } else { "" };
                Some(format!("{to}{rest}").replace('\\', "/") + end)
            });
            w.keep(&mut f, d, r, name.as_deref(), on)?;
        }
        pack_into(&mut w, add, on)?;
        w.finish(Some(d))?;
        Ok(())
    }
}

/// Makes a new ZIP file of files and folders, under these names.
pub fn pack(to: File, add: &[(PathBuf, String)], on: &mut On<'_>) -> Result<(), Fail> {
    let mut w = zip::Writer::new(to);
    pack_into(&mut w, add, on)?;
    w.finish(None)?;
    Ok(())
}

fn pack_into(w: &mut zip::Writer, add: &[(PathBuf, String)], on: &mut On<'_>) -> Result<(), Fail> {
    for (path, name) in add {
        pack_one(w, path, &name.replace('\\', "/"), on)?;
    }
    Ok(())
}

fn pack_one(w: &mut zip::Writer, path: &Path, name: &str, on: &mut On<'_>) -> Result<(), Fail> {
    use std::os::windows::fs::MetadataExt;
    let named = |e: std::io::Error| about(e.into(), &path.to_string_lossy());
    let m = std::fs::symlink_metadata(long(path)).map_err(named)?;
    if m.is_symlink() {
        return Ok(()); // not followed
    }
    if name.ends_with(crate::transfer::PART) {
        return Ok(()); // not whole yet: it may be this very archive, which would never end
    }
    if !m.is_dir() {
        let went = w.file(path, name, on);
        return went.map_err(|e| about(e, &path.to_string_lossy()));
    }
    w.folder(&format!("{name}/"), m.last_write_time())?;
    let mut all: Vec<_> = std::fs::read_dir(long(path))
        .map_err(named)?
        .flatten()
        .collect();
    all.sort_by_key(|e| e.file_name());
    for e in all {
        let name = format!("{name}/{}", e.file_name().to_string_lossy());
        pack_one(w, &e.path(), &name, on)?;
    }
    Ok(())
}

/// How much there is to pack: files and bytes.
pub fn amount_of(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::symlink_metadata(long(p)) else {
        return (0, 0);
    };
    if m.is_symlink() {
        return (0, 0);
    }
    if !m.is_dir() {
        return (1, m.len());
    }
    let all = std::fs::read_dir(long(p)).into_iter().flatten().flatten();
    all.map(|e| amount_of(&e.path()))
        .fold((1, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Says which file an error is about.
fn about(e: Fail, path: &str) -> Fail {
    match e {
        Fail::Other(s) => {
            let name = path.rsplit('\\').next().unwrap_or(path);
            Fail::Other(format!("\u{201C}{name}\u{201D}: {s}"))
        }
        e => e,
    }
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || !a.is_ascii() && !b.is_ascii() && a.to_lowercase() == b.to_lowercase()
}

/// What a path is called below a folder; `None` when it isn't in it. (Pure; unit tested.)
pub fn below<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    if folder.is_empty() {
        return Some(path).filter(|p| !p.is_empty());
    }
    let (head, rest) = (path.get(..folder.len())?, path.get(folder.len()..)?);
    let rest = rest.strip_prefix('\\')?;
    (same(head, folder) && !rest.is_empty()).then_some(rest)
}

/// Whether a path is `of`, or in it.
pub fn is_in(path: &str, of: &str) -> bool {
    same(path, of) || below(path, of).is_some()
}

fn is_wanted(path: &str, want: &[String]) -> bool {
    want.is_empty() || want.iter().any(|w| is_in(path, w))
}

/// The second, third ... file of a name: "sub\a (2).txt". (Pure; unit tested.)
pub fn numbered(path: &str, n: u64) -> String {
    let name = path.rfind('\\').map_or(0, |i| i + 1);
    let dot = path[name..].rfind('.').filter(|i| *i > 0);
    let (stem, ext) = path.split_at(dot.map_or(path.len(), |i| name + i));
    format!("{stem} ({n}){ext}")
}

/// Names files are unpacked under. Two that differ only in capitals are two in an archive, and
/// one to Windows: the second gets another. (The very same one again takes the place of the
/// first: so files are added to some kinds of archives once more.)
#[derive(Default)]
struct Names(HashMap<String, String>);

impl Names {
    fn take(&mut self, path: &str) -> String {
        let mut own = path.to_string();
        let mut n = 1;
        while self.0.get(&own.to_lowercase()).is_some_and(|p| p != path) {
            n += 1;
            own = numbered(path, n);
        }
        self.0.insert(own.to_lowercase(), path.into());
        own
    }
}

/// A file being unpacked: it has its time when it is closed.
struct Out {
    f: BufWriter<File>,
    modified: Option<u64>,
}

impl Out {
    fn new(path: &Path, modified: Option<u64>, zone: Option<u32>) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let f = File::create(path)?;
        if let Some(zone) = zone {
            // (Some drives have no place for it.)
            let _ = crow_win32::fileinfo::mark(path, zone);
        }
        Ok(Self {
            f: BufWriter::with_capacity(256 << 10, f),
            modified,
        })
    }

    /// Everything is there (what is only dropped may not be).
    fn done(mut self) -> std::io::Result<()> {
        self.f.flush()
    }
}

impl Write for Out {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.f.write(b)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.f.flush()
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        let _ = self.f.flush();
        let unix = self
            .modified
            .and_then(|t| t.checked_sub(116_444_736_000_000_000));
        if let Some(t) = unix {
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(t.saturating_mul(100));
            let _ = self.f.get_ref().set_modified(t);
        }
    }
}

// --- Files unpacked to be looked at --------------------------------------------------------

/// Where files are unpacked to be opened from an archive.
fn looking() -> PathBuf {
    std::env::temp_dir().join("CrowShell-archive")
}

/// Whether something is there.
pub fn is_ours(p: &Path) -> bool {
    p.starts_with(looking())
}

/// A new folder there.
pub fn place_to_look() -> std::io::Result<PathBuf> {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let dir = looking().join(format!("{:x}-{t:x}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Deletes what was unpacked there more than a day ago; what is still open stays.
pub fn tidy() {
    const DAY: std::time::Duration = std::time::Duration::from_secs(86_400);
    for e in std::fs::read_dir(looking()).into_iter().flatten().flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d > DAY));
        if old {
            unlock(&e.path());
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Files that are only to be read can't be deleted; now they can.
fn unlock(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_symlink() => {}
            Ok(t) if t.is_dir() => unlock(&e.path()),
            _ => set_read_only(&e.path(), false),
        }
    }
}

/// Makes a file one that is only to be read, or one that isn't.
pub fn set_read_only(p: &Path, on: bool) {
    let (add, take) = match on {
        true => (crow_win32::fileinfo::READ_ONLY, 0),
        false => (0, crow_win32::fileinfo::READ_ONLY),
    };
    let _ = crow_win32::fileinfo::set_attributes(p, add, take);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_lead_out_of_the_folder() {
        for (name, safe) in [
            ("a/b.txt", Some(r"a\b.txt")),
            ("./a//b.txt", Some(r"a\b.txt")),
            (r"a\b.txt", Some(r"a\b.txt")),
            ("/etc/passwd", Some(r"etc\passwd")),
            (r"C:\Windows\x.dll", Some(r"Windows\x.dll")),
            (r"\\server\share\x", Some(r"server\share\x")),
            ("../x", None),
            ("a/../../x", None),
            (r"a\..\x", None),
            ("", None),
            ("/", None),
            ("a/c:x", Some(r"a\c_x")),
            ("a/x.txt:stream", Some(r"a\x.txt_stream")),
            ("con", Some("_con")),
            ("a/NUL.txt", Some(r"a\_NUL.txt")),
            ("a. /b.", Some(r"a__\b_")),
            ("...", Some("___")),
            ("a\u{1}b", Some("a_b")),
        ] {
            assert_eq!(clean(name).as_deref(), safe, "{name}");
            if let Some(s) = clean(name) {
                let p = Path::new(r"C:\to").join(&s);
                assert!(p.starts_with(r"C:\to") && !s.contains(".."), "{s}");
            }
        }
        assert!(clean(&"x".repeat(5000)).unwrap().len() <= 240);
    }

    #[test]
    fn what_is_below() {
        assert_eq!(below(r"a\b\c", "a"), Some(r"b\c"));
        assert_eq!(below(r"A\b", "a"), Some("b"));
        assert_eq!(below("ab", "a"), None);
        assert_eq!(below("a", "a"), None);
        assert_eq!(below("a", ""), Some("a"));
        assert_eq!(below("ä", "x"), None);
        assert_eq!(below("日本", "abcd"), None);
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("crow-arc-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample(d: &Path) -> PathBuf {
        let src = d.join("src");
        std::fs::create_dir_all(src.join("sub").join("deep")).unwrap();
        std::fs::write(src.join("ä.txt"), b"alpha").unwrap();
        std::fs::write(src.join("中文.txt"), b"two").unwrap();
        std::fs::write(src.join("sub").join("b [1].txt"), b"beta").unwrap();
        std::fs::write(
            src.join("sub").join("deep").join("c.txt"),
            vec![7u8; 100_000],
        )
        .unwrap();
        src
    }

    fn checked(i: &Index, d: &Path) {
        let names = |inner: &str| {
            let mut v: Vec<String> = i.list(inner).unwrap().into_iter().map(|e| e.name).collect();
            v.sort();
            v
        };
        assert_eq!(names("src"), ["sub", "ä.txt", "中文.txt"]);
        assert_eq!(names(r"src\sub"), ["b [1].txt", "deep"]);
        assert!(i.list("nothing").is_none());
        assert!(i.list(r"src\sub").unwrap().iter().any(|e| e.is_dir));
        let found = i.find("", &crate::query::Query::new("c.txt"), 10);
        assert_eq!(found.len(), 1);
        assert!(found[0].path.ends_with(r"src\sub\deep\c.txt"));
        assert_eq!(i.amount(&[r"src\sub".into()]), (2, 100_004));
        // One of them, then all.
        let out = d.join("out");
        let mut bytes = 0;
        let mut on = |n: u64, _: &Path| {
            bytes += n;
            true
        };
        std::fs::create_dir_all(&out).unwrap();
        i.unpack(&[r"src\sub".into()], "src", &out, None, &mut on)
            .unwrap();
        assert_eq!(std::fs::read(out.join(r"sub\b [1].txt")).unwrap(), b"beta");
        assert!(out.join(r"sub\deep\c.txt").is_file() && !out.join("ä.txt").exists());
        assert!(bytes >= 100_004);
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        i.unpack(&[], "", &out, None, &mut |_, _| true).unwrap();
        assert_eq!(std::fs::read(out.join(r"src\中文.txt")).unwrap(), b"two");
        let when = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        let (a, b) = (when(&out.join(r"src\ä.txt")), when(&d.join(r"src\ä.txt")));
        let off = a.duration_since(b).unwrap_or_else(|e| e.duration());
        assert!(off.as_secs() < 3);
        // Stopping it stops it.
        let r = i.unpack(&[], "", &out, None, &mut |_, _| false);
        assert!(matches!(r, Err(Fail::Stopped)));
        // What comes from the internet comes from there unpacked, too (and is as old).
        use crow_win32::fileinfo::{from_internet, mark, unblock};
        let all = [r"src\ä.txt", r"src\sub\deep\c.txt"].map(|f| out.join(f));
        assert!(all.iter().all(|f| !from_internet(f)));
        mark(&i.file, 3).unwrap();
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        i.unpack(&[], "", &out, None, &mut |_, _| true).unwrap();
        assert!(all.iter().all(|f| from_internet(f)));
        assert!(when(&all[0]) == a && std::fs::read(&all[0]).unwrap() == b"alpha");
        unblock(&i.file).unwrap();
        std::fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn zip_files_are_folders() {
        let t = Temp::new("zip");
        let src = sample(&t.0);
        let zip = t.0.join("x.zip");
        let f = File::create(&zip).unwrap();
        pack(f, &[(src, "src".into())], &mut |_, _| true).unwrap();
        assert_eq!(split(&zip.join("src")), Some((zip.clone(), "src".into())));
        assert_eq!(split(&zip), Some((zip.clone(), String::new())));
        assert_eq!(split(&t.0), None);
        assert!(Index::quick(&zip));
        let i = Index::read(&zip).unwrap();
        assert!(i.current());
        checked(&i, &t.0);

        // Something out, something renamed, something in.
        std::fs::write(t.0.join("new.txt"), b"new").unwrap();
        let next = t.0.join("y.zip");
        i.rewrite(
            File::create(&next).unwrap(),
            &|p| p == r"src\ä.txt",
            Some((r"src\sub", r"src\other")),
            &[(t.0.join("new.txt"), r"src\new.txt".into())],
            &mut |_, _| true,
        )
        .unwrap();
        let i = Index::read(&next).unwrap();
        let mut all: Vec<&str> = i.items.iter().map(|i| i.path.as_str()).collect();
        all.sort();
        assert_eq!(
            all,
            [
                "src",
                r"src\new.txt",
                r"src\other",
                r"src\other\b [1].txt",
                r"src\other\deep",
                r"src\other\deep\c.txt",
                r"src\中文.txt",
            ]
        );
        let out = t.0.join("out2");
        std::fs::create_dir_all(&out).unwrap();
        i.unpack(&[], "", &out, None, &mut |_, _| true).unwrap();
        assert_eq!(std::fs::read(out.join(r"src\new.txt")).unwrap(), b"new");
    }

    /// The other kinds, by Windows' own tar.
    #[test]
    fn other_archives_are_folders() {
        let t = Temp::new("tar");
        sample(&t.0);
        for kind in ["x.7z", "x.tar.gz", "x.tgz", "日本.tar"] {
            let ext = kind.split_once('.').unwrap().1;
            let made = format!("made.{ext}");
            let ok = std::process::Command::new(crow_win32::elevated::system32("tar.exe"))
                .current_dir(&t.0)
                .args(["-a", "-cf", &made, "src"])
                .status()
                .unwrap();
            assert!(ok.success());
            let file = t.0.join(kind);
            std::fs::rename(t.0.join(&made), &file).unwrap();
            checked(&Index::read(&file).unwrap(), &t.0);
        }
        std::fs::write(t.0.join("junk.7z"), b"this is no archive").unwrap();
        assert!(Index::read(&t.0.join("junk.7z")).is_err());
    }

    /// Reads an archive of one's own: `CROW_ARCHIVE` (and `CROW_PASSWORD`).
    #[test]
    #[ignore = "needs an archive"]
    fn reads_an_archive() {
        let file = PathBuf::from(std::env::var("CROW_ARCHIVE").unwrap());
        let password = std::env::var("CROW_PASSWORD").ok();
        let t = Temp::new("own");
        let now = std::time::Instant::now();
        let i = Index::read(&file).unwrap();
        println!("{} things in {:?}", i.items.len(), now.elapsed());
        let now = std::time::Instant::now();
        let r = i.unpack(&[], "", &t.0, password.as_deref(), &mut |_, _| true);
        println!("{r:?} in {:?}", now.elapsed());
        fn show(d: &Path) {
            for e in std::fs::read_dir(d).unwrap().flatten().take(20) {
                println!("{} {}", e.path().display(), e.metadata().unwrap().len());
                if e.path().is_dir() {
                    show(&e.path());
                }
            }
        }
        show(&t.0);
        let now = std::time::Instant::now();
        let again = std::env::temp_dir().join(format!("crow-again-{}.zip", std::process::id()));
        let f = File::create(&again).unwrap();
        let mut n = 0;
        pack(f, &[(t.0.clone(), "x".into())], &mut |b, _| {
            n += b;
            true
        })
        .unwrap();
        let size = std::fs::metadata(&again).unwrap().len();
        println!("packed {n} bytes into {size} in {:?}", now.elapsed());
        let i = Index::read(&again).unwrap();
        let out = Temp::new("again");
        i.unpack(&[], "", &out.0, None, &mut |_, _| true).unwrap();
        let _ = std::fs::remove_file(&again);
    }

    #[test]
    fn one_packed_file() {
        let t = Temp::new("gz");
        let mut b = vec![0x1F, 0x8B, 8, 8, 0, 0, 0, 0, 0, 0];
        b.extend(b"name.txt\0");
        b.extend(deflate::deflate(b"hello", 0, true));
        b.extend(zip::crc32(0, b"hello").to_le_bytes());
        b.extend(5u32.to_le_bytes());
        let f = t.0.join("a.txt.gz");
        std::fs::write(&f, b).unwrap();
        let i = Index::read(&f).unwrap();
        assert_eq!(i.items.len(), 1);
        assert_eq!((i.items[0].path.as_str(), i.items[0].size), ("a.txt", 5));
        let out = t.0.join("out");
        std::fs::create_dir_all(&out).unwrap();
        i.unpack(&[], "", &out, None, &mut |_, _| true).unwrap();
        assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"hello");
        // Two of them, one after the other, are one.
        let one = std::fs::read(&f).unwrap();
        std::fs::write(&f, [&one[..], &one[..], &[0; 30]].concat()).unwrap();
        let i = Index::read(&f).unwrap();
        i.unpack(&[], "", &out, None, &mut |_, _| true).unwrap();
        assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"hellohello");
        // A damaged one says so.
        let mut bad = one.clone();
        let at = bad.len() - 8;
        bad[at] ^= 1;
        std::fs::write(&f, bad).unwrap();
        let i = Index::read(&f).unwrap();
        assert!(i.unpack(&[], "", &out, None, &mut |_, _| true).is_err());
    }

    /// Two names that are one to Windows, and things the size of which is not to be believed.
    #[test]
    fn nothing_in_an_archive_is_lost_or_believed() {
        let t = Temp::new("odd");
        for (n, s) in [("a", "one"), ("b", "two"), ("c", "three")] {
            std::fs::write(t.0.join(n), s).unwrap();
        }
        let zip = t.0.join("x.zip");
        let of = |n: &str, name: &str| (t.0.join(n), name.to_string());
        let add = [of("a", r"d\Read.me"), of("b", r"d\read.ME"), of("c", "c")];
        pack(File::create(&zip).unwrap(), &add, &mut |_, _| true).unwrap();
        let out = t.0.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let i = Index::read(&zip).unwrap();
        i.unpack(&[], "", &out, None, &mut |_, _| true).unwrap();
        let read = |n: &str| std::fs::read_to_string(out.join("d").join(n)).unwrap();
        assert_eq!(
            [read("Read.me"), read("read (2).ME")],
            ["one".to_string(), "two".into()]
        );
        // Whatever bytes are wrong in it: an error, or a file that is right.
        let whole = std::fs::read(&zip).unwrap();
        let bad = t.0.join("bad.zip");
        for at in 0..whole.len() {
            for v in [0xFF, whole[at] ^ 0x10] {
                let mut b = whole.clone();
                b[at] = v;
                std::fs::write(&bad, &b).unwrap();
                let _ = std::fs::remove_dir_all(&out);
                std::fs::create_dir_all(&out).unwrap();
                if let Ok(i) = Index::read(&bad) {
                    let _ = i.amount(&[]);
                    let _ = i.list("");
                    let _ = i.unpack(&[], "", &out, None, &mut |_, _| true);
                    let to = File::create(t.0.join("again.zip")).unwrap();
                    let _ = i.rewrite(to, &|_| false, None, &[], &mut |_, _| true);
                }
            }
        }
        for n in 0..whole.len() {
            std::fs::write(&bad, &whole[..n]).unwrap();
            let _ = Index::read(&bad);
        }
        // A list that breaks off: what can be read of it can, and it stays as it is.
        let heads: Vec<usize> = (0..whole.len() - 4)
            .filter(|&i| whole[i..].starts_with(b"PK\x01\x02"))
            .collect();
        let mut b = whole.clone();
        b[heads[1]] = b'X';
        std::fs::write(&bad, &b).unwrap();
        let i = Index::read(&bad).unwrap();
        assert_eq!(i.items.len(), 1);
        let to = File::create(t.0.join("again.zip")).unwrap();
        let r = i.rewrite(to, &|_| false, None, &[], &mut |_, _| true);
        assert!(matches!(r, Err(Fail::Other(_))));
    }

    /// Damaged archives are read as far as they can be, or not at all.
    #[test]
    fn damaged_archives_do_no_harm() {
        use crate::fuzz::{Rng, rounds};
        let d = Temp::new("fuzz");
        std::fs::write(d.0.join("a.txt"), "some text of no account ".repeat(20)).unwrap();
        let zip = d.0.join("x.zip");
        let mut w = zip::Writer::new(File::create(&zip).unwrap());
        w.folder("ä/", 133_000_000_000_000_000).unwrap();
        for name in ["ä/a.txt", "b", "c/d/e"] {
            w.file(&d.0.join("a.txt"), name, &mut |_, _| true).unwrap();
        }
        w.finish(None).unwrap();
        let mut tar = Vec::new();
        for (kind, name, text) in [
            (b'x', "pax", "17 path=a/\u{e4}.txt\n"),
            (b'0', "a", "text"),
            (b'L', "long", "a/long/name"),
            (b'5', "folder/", ""),
            (b'1', "same", ""),
        ] {
            let mut h = vec![0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[124..136].copy_from_slice(format!("{:011o}\0", text.len()).as_bytes());
            h[156] = kind;
            h[257..263].copy_from_slice(b"ustar\0");
            h.extend(text.bytes());
            h.resize(h.len().next_multiple_of(512), 0);
            tar.extend(h);
        }
        tar.resize(tar.len() + 1024, 0);
        let mut gzip = vec![0x1F, 0x8B, 8, 8, 1, 2, 3, 4, 0, 0, b'n', 0];
        gzip.extend(deflate::deflate(&tar, 0, true));
        gzip.extend(zip::crc32(0, &tar).to_le_bytes());
        gzip.extend((tar.len() as u32).to_le_bytes());
        let good = [
            ("x.zip", std::fs::read(&zip).unwrap()),
            ("x.tar", tar),
            ("x.gz", gzip),
        ];
        for seed in 0..rounds(40) {
            let mut g = Rng::new(seed);
            let (name, b) = g.pick(&good);
            let p = d.0.join(name);
            let mut b = b.clone();
            if seed > 2 {
                g.damage(&mut b);
            }
            std::fs::write(&p, &b).unwrap();
            // (Not Windows' tar: that takes its time.)
            if !is_zip(&p) && gz(&p).is_none() && tar::own(&p).is_none() {
                assert!(seed > 2);
                continue;
            }
            let Ok(i) = Index::read(&p) else {
                assert!(seed > 2, "{name}");
                continue;
            };
            for inner in ["", "ä", "c", "c\\d"] {
                for e in i.list(inner).unwrap_or_default() {
                    assert!(e.path.starts_with(&p));
                }
                i.find(inner, &crate::query::Query::new("a"), 10);
            }
            let to = d.0.join("to");
            let _ = std::fs::remove_dir_all(&to);
            let _ = std::fs::create_dir(&to);
            let mut bytes = 0;
            let mut on = |n: u64, p: &Path| {
                bytes += n;
                assert!(p.components().all(|c| c.as_os_str() != ".."));
                bytes < 1 << 20
            };
            if i.amount(&[]).1 < 1 << 24 {
                let _ = i.unpack(&[], "", &to, None, &mut on);
            }
        }
    }
}
