//! Pictures kept on disk just as they are shown, so that they are there at once the next time:
//! the wallpaper at the size of the display, the dock's glass, icons. No decoding, no scaling,
//! no Direct3D: a wallpaper goes from the file to the window in slices of a megabyte.
//!
//! They are copies of what can be made again: each has a key that says what it was made from,
//! and a file with another key, or one that is cut short, counts as not there. They are in
//! `%LOCALAPPDATA%\CrowShell\kept`, which may be emptied at any time.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-setdibitstodevice>

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crow_win32::Win;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, ReleaseDC, SetDIBitsToDevice,
};

use crate::{FIRST_FRAME, Pixels};

const MAGIC: &[u8; 8] = b"CROWPIC1";
/// A longer key or name than any of ours: the file is not.
const MAX_TEXT: u32 = 16 * 1024;
/// A larger picture than any display.
const MAX_SIDE: u32 = 32 * 1024;
/// How much of a picture is in memory at a time while it is shown.
const SLICE: usize = 1024 * 1024;

fn path(name: &str) -> Option<PathBuf> {
    // For checks: pictures of their own.
    let dir = match std::env::var_os("CROWSHELL_KEPT") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"CrowShell\kept"),
    };
    Some(dir.join(name))
}

/// What a file is now, for a key: its size and when it was changed.
pub fn stamp(file: &str) -> String {
    let Ok(m) = std::fs::metadata(file) else {
        return "-".into();
    };
    let t = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    format!("{},{}", m.len(), t.map_or(0, |t| t.as_micros()))
}

fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn number(from: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    from.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn text(from: &mut impl Read) -> io::Result<String> {
    let len = number(from)?;
    if len > MAX_TEXT {
        return Err(bad());
    }
    let mut b = vec![0u8; len as usize];
    from.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| bad())
}

fn put_text(to: &mut impl Write, s: &str) -> io::Result<()> {
    to.write_all(&(s.len() as u32).to_le_bytes())?;
    to.write_all(s.as_bytes())
}

/// Width and height.
fn size(from: &mut impl Read) -> io::Result<(u32, u32)> {
    let (w, h) = (number(from)?, number(from)?);
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(bad());
    }
    Ok((w, h))
}

/// Writes a file so that it is either the old one or all of the new one.
fn replace(name: &str, write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>) {
    let Some(path) = path(name) else { return };
    // Of its own: another thread may be writing the same one.
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let new = path.with_extension(format!("{}-{n}.new", std::process::id()));
    let done = (|| {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = BufWriter::with_capacity(SLICE, File::create(&new)?);
        f.write_all(MAGIC)?;
        write(&mut f)?;
        f.flush()?;
        drop(f);
        std::fs::rename(&new, &path)
    })();
    if let Err(e) = done {
        let _ = std::fs::remove_file(&new);
        eprintln!("{name} not kept: {e}");
    }
}

fn open(name: &str) -> Option<File> {
    let mut f = File::open(path(name)?).ok()?;
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic).ok()?;
    (&magic == MAGIC).then_some(f)
}

/// The key of what is kept as `name`.
pub fn key(name: &str) -> Option<String> {
    text(&mut open(name)?).ok()
}

/// Keeps a picture, which was made from what `key` says.
pub fn keep(name: &str, key: &str, p: &Pixels) {
    keep_pixels(name, key, (p.width, p.height), &p.data);
}

/// [`keep`], of pixels (premultiplied BGRA) by themselves.
pub fn keep_pixels(name: &str, key: &str, (width, height): (u32, u32), data: &[u8]) {
    replace(name, |f| {
        put_text(f, key)?;
        f.write_all(&width.to_le_bytes())?;
        f.write_all(&height.to_le_bytes())?;
        f.write_all(data)
    });
}

/// The file of the picture `key`, at its first pixel, and the picture's size.
fn picture(name: &str, key: &str) -> Option<(File, (u32, u32))> {
    let mut f = open(name)?;
    if text(&mut f).ok()? != key {
        return None;
    }
    let size = size(&mut f).ok()?;
    let start = MAGIC.len() as u64 + 4 + key.len() as u64 + 8;
    let all = start + u64::from(size.0) * u64::from(size.1) * 4;
    (f.metadata().ok()?.len() == all).then_some((f, size))
}

/// How large the picture kept as `name` is, if it was made from what `key` says.
pub fn dimensions(name: &str, key: &str) -> Option<(u32, u32)> {
    picture(name, key).map(|(_, size)| size)
}

/// Some rows of the picture kept as `name`, if it was made from what `key` says and has them.
pub fn rows(name: &str, key: &str, rows: core::ops::Range<u32>) -> Option<Pixels> {
    let (mut f, (width, height)) = picture(name, key)?;
    if rows.start > rows.end || rows.end > height {
        return None;
    }
    let row = width as usize * 4;
    let skip = i64::from(rows.start) * row as i64;
    f.seek(SeekFrom::Current(skip)).ok()?;
    Some(Pixels {
        width,
        height: rows.len() as u32,
        data: read(&mut f, row * rows.len())?,
    })
}

/// So many bytes, into memory that isn't cleared before.
fn read(f: &mut File, len: usize) -> Option<Vec<u8>> {
    let mut data = Vec::with_capacity(len);
    f.take(len as u64).read_to_end(&mut data).ok()?;
    (data.len() == len).then_some(data)
}

/// The picture kept as `name`, if it was made from what `key` says.
pub fn pixels(name: &str, key: &str) -> Option<Pixels> {
    let (mut f, (width, height)) = picture(name, key)?;
    Some(Pixels {
        width,
        height,
        data: read(&mut f, width as usize * height as usize * 4)?,
    })
}

/// Shows the picture kept as `name` in a window of just its size, if it was made from what
/// `key` says; whether it did. From `WM_PAINT`.
pub fn show(win: Win, name: &str, key: &str) -> bool {
    let Some((mut f, size)) = picture(name, key).filter(|(_, s)| *s == win.client_size_px()) else {
        return false;
    };
    let row = size.0 as usize * 4;
    let rows = (SLICE / row).max(1);
    let mut slice = vec![0u8; rows * row];
    for y in (0..size.1).step_by(rows) {
        let n = rows.min((size.1 - y) as usize);
        let data = &mut slice[..n * row];
        if f.read_exact(data).is_err() || !put(win, (size.0, n as u32), y, data) {
            return false;
        }
    }
    FIRST_FRAME.mark("first frame, kept");
    true
}

/// Shows a picture in a window of just its size. From `WM_PAINT`.
pub fn show_pixels(win: Win, p: &Pixels) -> bool {
    let size = (p.width, p.height);
    let there = p.data.len() == p.width as usize * p.height as usize * 4;
    let shown = there && put(win, size, 0, &p.data);
    if shown {
        FIRST_FRAME.mark("first frame");
    }
    shown
}

/// Puts rows of pixels (opaque, BGRA) into the window, `y` pixels from its top.
fn put(win: Win, (w, h): (u32, u32), y: u32, data: &[u8]) -> bool {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // negative: from the top down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    debug_assert_eq!(data.len(), w as usize * h as usize * 4);
    let hwnd = win.hwnd().raw();
    // SAFETY: `data` holds `h` rows of `w` 32-bit pixels, as `bmi` says (checked by the
    // callers), and both outlive the call; the window's DC is released.
    unsafe {
        let dc = GetDC(Some(hwnd));
        let lines = SetDIBitsToDevice(
            dc,
            0,
            y as i32,
            w,
            h,
            0,
            0,
            0,
            h,
            data.as_ptr().cast(),
            &bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(Some(hwnd), dc);
        lines > 0
    }
}

/// A small picture of many kept in one file, such as an icon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    /// What it is the picture of.
    pub name: String,
    /// Something to know about it without looking (a label).
    pub note: String,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA; empty where there is no picture.
    pub data: Vec<u8>,
}

/// Keeps pictures together.
pub fn keep_items(name: &str, key: &str, items: &[Item]) {
    replace(name, |f| {
        put_text(f, key)?;
        f.write_all(&(items.len() as u32).to_le_bytes())?;
        for i in items {
            put_text(f, &i.name)?;
            put_text(f, &i.note)?;
            f.write_all(&i.width.to_le_bytes())?;
            f.write_all(&i.height.to_le_bytes())?;
            f.write_all(&i.data)?;
        }
        Ok(())
    });
}

/// The pictures kept together as `name`, if they were made for what `key` says.
pub fn items(name: &str, key: &str) -> Vec<Item> {
    let all = || -> Option<Vec<Item>> {
        let mut b = Vec::new();
        open(name)?.read_to_end(&mut b).ok()?;
        let from = &mut b.as_slice();
        if text(from).ok()? != key {
            return None;
        }
        read_items(from).ok()
    };
    all().unwrap_or_default()
}

fn read_items(from: &mut &[u8]) -> io::Result<Vec<Item>> {
    read_each(from, |mut i, data, _| {
        i.data = data.to_vec();
        i
    })
}

/// `f` gets each picture without its pixels, its pixels, and how many bytes are after them.
fn read_each<T>(
    from: &mut &[u8],
    mut f: impl FnMut(Item, &[u8], usize) -> T,
) -> io::Result<Vec<T>> {
    let n = number(from)?;
    let mut v = Vec::new();
    for _ in 0..n {
        let (name, note) = (text(from)?, text(from)?);
        let (width, height) = size(from)?;
        let len = width as usize * height as usize * 4;
        let (data, rest) = from.split_at_checked(len).ok_or_else(bad)?;
        *from = rest;
        let item = Item {
            name,
            note,
            width,
            height,
            data: Vec::new(),
        };
        v.push(f(item, data, rest.len()));
    }
    Ok(v)
}

/// Small pictures that stay in their file until they are drawn ([`crate::Image::from_kept`]).
/// The file can be replaced meanwhile: these are the old one's, as long as anything has them.
#[derive(Debug)]
pub struct Sheet {
    file: File,
    items: Vec<Held>,
}

/// One of a [`Sheet`].
#[derive(Clone, Debug)]
pub struct Held {
    pub name: String,
    pub note: String,
    pub width: u32,
    pub height: u32,
    at: u64,
}

impl Sheet {
    /// What was kept together as `name`, if it was made for what `key` says.
    pub fn open(name: &str, key: &str) -> Option<Arc<Self>> {
        Self::open_with(name, key, |_| ())
    }

    /// The same; `each` gets the pixels of one after the other.
    pub fn open_with(name: &str, key: &str, mut each: impl FnMut(&[u8])) -> Option<Arc<Self>> {
        let file = open(name)?;
        let mut b = Vec::new();
        (&file).read_to_end(&mut b).ok()?;
        let mut from = b.as_slice();
        if text(&mut from).ok()? != key {
            return None;
        }
        let whole = (MAGIC.len() + b.len()) as u64;
        let items = read_each(&mut from, |i, data, rest| {
            each(data);
            Held {
                name: i.name,
                note: i.note,
                width: i.width,
                height: i.height,
                at: whole - (rest + data.len()) as u64,
            }
        });
        let items = items.ok()?;
        Some(Arc::new(Self { file, items }))
    }

    /// The picture kept as `name`, if it was made from what `key` says, as many that are
    /// `width` by `height` pixels: one after the other, whatever the width of the whole is.
    pub fn of_picture(name: &str, key: &str, (width, height): (u32, u32)) -> Option<Arc<Self>> {
        let (mut file, (w, h)) = picture(name, key)?;
        let all = u64::from(w) * u64::from(h) * 4;
        let one = u64::from(width) * u64::from(height) * 4;
        let start = file.stream_position().ok()?;
        let held = |n| Held {
            name: String::new(),
            note: String::new(),
            width,
            height,
            at: start + n * one,
        };
        let items = (0..all.checked_div(one)?).map(held).collect();
        Some(Arc::new(Self { file, items }))
    }

    pub fn items(&self) -> &[Held] {
        &self.items
    }

    /// The pixels of one.
    pub fn pixels(&self, i: usize) -> Option<Pixels> {
        let Held {
            width, height, at, ..
        } = *self.items.get(i)?;
        let mut data = vec![0u8; width as usize * height as usize * 4];
        let mut got = 0;
        while got < data.len() {
            match self.file.seek_read(&mut data[got..], at + got as u64) {
                Ok(0) | Err(_) => return None,
                Ok(n) => got += n,
            }
        }
        Some(Pixels {
            width,
            height,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_there_again_only_for_their_key() {
        let dir = std::env::temp_dir().join("crowshell-kept-test");
        let _ = std::fs::remove_dir_all(&dir);
        // SAFETY: no other test of this crate reads or writes this variable.
        unsafe { std::env::set_var("CROWSHELL_KEPT", &dir) };
        let p = Pixels {
            width: 3,
            height: 2,
            data: (0..24).collect(),
        };
        assert!(pixels("a", "k").is_none());
        keep("a", "k", &p);
        assert_eq!(key("a").as_deref(), Some("k"));
        assert_eq!(pixels("a", "k").unwrap().data, p.data);
        assert!(pixels("a", "other").is_none());
        assert_eq!(dimensions("a", "k"), Some((3, 2)));
        assert_eq!(rows("a", "k", 1..2).unwrap().data, p.data[12..]);
        assert_eq!(rows("a", "k", 0..2).unwrap().data, p.data);
        assert!(rows("a", "k", 1..3).is_none() && rows("a", "other", 0..1).is_none());
        let sheet = Sheet::of_picture("a", "k", (1, 2)).unwrap();
        assert_eq!(sheet.items().len(), 3);
        assert_eq!(sheet.pixels(2).unwrap().data, p.data[16..]);
        // Cut short: not there.
        let f = dir.join("a");
        let b = std::fs::read(&f).unwrap();
        std::fs::write(&f, &b[..b.len() - 1]).unwrap();
        assert!(pixels("a", "k").is_none());
        std::fs::write(&f, b"something else").unwrap();
        assert!(pixels("a", "k").is_none());

        let icons = [
            Item {
                name: r"C:\Ümlaut.lnk".into(),
                note: "Ümlaut".into(),
                width: 1,
                height: 2,
                data: vec![1, 2, 3, 4, 5, 6, 7, 8],
            },
            Item::default(),
        ];
        keep_items("b", "48", &icons);
        assert_eq!(items("b", "48"), icons);
        let sheet = Sheet::open("b", "48").unwrap();
        assert!(Sheet::open("b", "96").is_none());
        for (i, icon) in icons.iter().enumerate() {
            let held = &sheet.items()[i];
            assert_eq!((&held.name, &held.note), (&icon.name, &icon.note));
            assert_eq!(sheet.pixels(i).unwrap().data, icon.data);
        }
        assert!(sheet.pixels(icons.len()).is_none());
        // Replaced and gone, but whoever has it still reads the old one.
        keep_items("b", "new", &[]);
        assert!(Sheet::open("b", "new").unwrap().items().is_empty());
        assert_eq!(sheet.pixels(0).unwrap().data, icons[0].data);
        keep_items("b", "48", &icons);
        assert!(items("b", "96").is_empty());
        let f = dir.join("b");
        let b = std::fs::read(&f).unwrap();
        for n in 0..b.len() {
            std::fs::write(&f, &b[..n]).unwrap();
            assert!(items("b", "48").is_empty(), "{n} bytes");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
