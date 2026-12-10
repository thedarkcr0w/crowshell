//! The clipboard history's model (pure; unit tested): text and pictures copied since the dock
//! started, newest first, pinned items first. Copying something already in the list moves it
//! to the top. Only pinned text is saved (`%LOCALAPPDATA%\CrowShell\clipboard-pins.txt`); the
//! rest lives in memory and is gone when the dock exits. The clipboard reader skips what apps
//! mark private (see `crow_win32::clipboard::read`).
//!
//! Pictures are kept compressed, in memory only (they can be private): the clipboard has them as
//! plain pixels, 15 MB for a screenshot at 2560 x 1440, and thirty of those would be most of
//! what the dock uses. Those that take more than [`MAX_BYTES`] together make the oldest go.

use std::hash::{DefaultHasher, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crow_render::Pixels;
use crow_win32::clipboard::Clip;
use crow_win32::compress;

/// Unpinned items kept, unless the user says how many.
const MAX: usize = 30;
/// How much memory the unpinned pictures (compressed) and long texts may take.
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// A text that counts as long: thirty of those that are shorter don't matter.
const LONG: usize = 64 * 1024;
const THUMB_W: u32 = 340;
const THUMB_H: u32 = 180;

#[derive(Clone)]
pub enum Content {
    Text(String),
    Image {
        dib: Arc<Picture>,
        width: u32,
        height: u32,
        /// A small premultiplied copy for the list; `None` for bitmaps we cannot read.
        thumb: Option<Rc<Thumb>>,
    },
}

pub struct Thumb {
    width: u32,
    height: u32,
    data: Arc<Picture>,
}

impl Thumb {
    fn new(p: Pixels) -> Self {
        Self {
            width: p.width,
            height: p.height,
            data: Picture::new(p.data, 0),
        }
    }

    pub fn pixels(&self) -> Option<Pixels> {
        Some(Pixels {
            width: self.width,
            height: self.height,
            data: self.data.bytes()?.to_vec(),
        })
    }
}

/// A copied picture's `CF_DIB` bytes, or a small copy's pixels.
pub struct Picture {
    len: usize,
    hash: u64,
    stored: Mutex<Stored>,
}

enum Stored {
    Plain(Arc<Vec<u8>>),
    Packed(Vec<u8>),
}

/// Smaller pictures are not worth a thread.
const PACK_FROM: usize = 64 * 1024;

fn hash(dib: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(dib);
    h.finish()
}

impl Picture {
    /// Keeps `dib`, and compresses it on a thread of its own.
    fn new(dib: Vec<u8>, hash: u64) -> Arc<Self> {
        let plain = Arc::new(dib);
        let picture = Arc::new(Self {
            len: plain.len(),
            hash,
            stored: Mutex::new(Stored::Plain(plain.clone())),
        });
        if picture.len >= PACK_FROM {
            let keep = picture.clone();
            let spawned = std::thread::Builder::new()
                .name("clip-pack".into())
                .spawn(move || {
                    if let Some(packed) = compress::pack(&plain)
                        && let Ok(mut stored) = keep.stored.lock()
                    {
                        *stored = Stored::Packed(packed);
                    }
                });
            if let Err(e) = spawned {
                eprintln!("clipboard picture stays uncompressed: {e}");
            }
        }
        picture
    }

    /// The bytes as they were copied.
    pub fn bytes(&self) -> Option<Arc<Vec<u8>>> {
        match &*self.stored.lock().ok()? {
            Stored::Plain(p) => Some(p.clone()),
            Stored::Packed(p) => compress::unpack(p, self.len).map(Arc::new),
        }
    }

    /// How much memory it takes. Nothing yet, while it is being compressed.
    fn takes(&self) -> usize {
        match self.stored.lock().as_deref() {
            Ok(Stored::Plain(p)) if Arc::strong_count(p) > 1 => 0,
            Ok(Stored::Plain(p)) => p.len(),
            Ok(Stored::Packed(p)) => p.len(),
            Err(_) => 0,
        }
    }

    fn is(&self, dib: &[u8], its_hash: u64) -> bool {
        self.len == dib.len()
            && self.hash == its_hash
            && self.bytes().is_some_and(|b| b.as_slice() == dib)
    }
}

#[derive(Clone)]
pub struct Item {
    pub id: u64,
    pub content: Content,
    pub pinned: bool,
    pub at: Instant,
}

#[derive(Default)]
pub struct History {
    items: Vec<Item>,
    /// Unpinned ones.
    most: usize,
    next_id: u64,
}

impl History {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            most: MAX,
            next_id: 1,
        }
    }

    /// Adds what was copied; true when the list changed.
    pub fn add(&mut self, clip: Clip) -> bool {
        let picture_hash = match &clip {
            Clip::Dib(dib) => hash(dib),
            Clip::Text(_) => 0,
        };
        let same = self.items.iter().position(|i| match (&i.content, &clip) {
            (Content::Text(a), Clip::Text(b)) => a == b,
            (Content::Image { dib, .. }, Clip::Dib(b)) => dib.is(b, picture_hash),
            _ => false,
        });
        if let Some(pos) = same {
            let mut item = self.items.remove(pos);
            item.at = Instant::now();
            self.items.insert(0, item);
            return pos != 0;
        }
        let content = match clip {
            Clip::Text(t) => Content::Text(t),
            Clip::Dib(dib) => {
                let (width, height) = dib_size(&dib).unwrap_or((0, 0));
                let thumb = decode_dib(&dib, THUMB_W, THUMB_H);
                let thumb = thumb.map(|p| Rc::new(Thumb::new(p)));
                Content::Image {
                    dib: Picture::new(dib, picture_hash),
                    width,
                    height,
                    thumb,
                }
            }
        };
        let id = self.next_id;
        self.next_id += 1;
        self.items.insert(
            0,
            Item {
                id,
                content,
                pinned: false,
                at: Instant::now(),
            },
        );
        self.keep(self.most);
        true
    }

    /// Keeps so many unpinned items at most, and drops the oldest beyond that; and the oldest
    /// pictures, and long texts, beyond [`MAX_BYTES`].
    pub fn keep(&mut self, most: usize) {
        self.most = most;
        self.keep_within(MAX_BYTES);
    }

    fn keep_within(&mut self, bytes: usize) {
        let (most, mut unpinned, mut taken) = (self.most, 0, 0);
        let (mut pictures, mut texts) = (0, 0);
        self.items.retain(|i| {
            if i.pinned {
                return true;
            }
            unpinned += 1;
            match &i.content {
                Content::Image { dib, .. } => {
                    pictures += 1;
                    taken += dib.takes();
                    // The newest stays, however large it is.
                    if pictures > 1 && taken > bytes {
                        return false;
                    }
                }
                Content::Text(t) if t.len() >= LONG => {
                    texts += 1;
                    taken += t.len();
                    if texts > 1 && taken > bytes {
                        return false;
                    }
                }
                Content::Text(_) => {}
            }
            unpinned <= most
        });
    }

    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|i| i.id != id);
    }

    /// Pins or unpins; true when it was pinned.
    pub fn toggle_pin(&mut self, id: u64) -> bool {
        match self.items.iter_mut().find(|i| i.id == id) {
            Some(i) => {
                i.pinned = !i.pinned;
                i.pinned
            }
            None => false,
        }
    }

    /// Removes everything but the pinned items.
    pub fn clear(&mut self) {
        self.items.retain(|i| i.pinned);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Pinned items, then the rest, newest first; text matching `query` (case ignored), and
    /// pictures when the query is empty or part of "image".
    pub fn view(&self, query: &str) -> Vec<&Item> {
        let q = query.trim().to_lowercase();
        let keep = |i: &&Item| match &i.content {
            Content::Text(t) => q.is_empty() || t.to_lowercase().contains(&q),
            Content::Image { .. } => q.is_empty() || "image picture".contains(&q),
        };
        let mut v: Vec<&Item> = self
            .items
            .iter()
            .filter(|i| i.pinned)
            .filter(keep)
            .collect();
        v.extend(self.items.iter().filter(|i| !i.pinned).filter(keep));
        v
    }

    /// Pinned text, one item per line (backslash, CR and LF escaped).
    pub fn pins_text(&self) -> String {
        self.items
            .iter()
            .rev()
            .filter(|i| i.pinned)
            .filter_map(|i| match &i.content {
                Content::Text(t) => Some(escape(t)),
                Content::Image { .. } => None,
            })
            .map(|l| l + "\n")
            .collect()
    }

    /// Restores pins saved by [`History::pins_text`].
    pub fn load_pins(&mut self, text: &str) {
        for line in text.lines().filter(|l| !l.is_empty()) {
            self.add(Clip::Text(unescape(line)));
            if let Some(first) = self.items.first_mut() {
                first.pinned = true;
            }
        }
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// Width and height of a `CF_DIB` (BITMAPINFOHEADER and its larger versions).
pub fn dib_size(dib: &[u8]) -> Option<(u32, u32)> {
    let w = u32_at(dib, 4)? as i32;
    let h = u32_at(dib, 8)? as i32;
    Some((w.unsigned_abs(), h.unsigned_abs()))
}

/// A 24- or 32-bit uncompressed (or bit-field) `CF_DIB`, scaled to fit `max_w` by `max_h`
/// (never enlarged), as premultiplied BGRA. `None` for other formats.
pub fn decode_dib(dib: &[u8], max_w: u32, max_h: u32) -> Option<Pixels> {
    let header = u32_at(dib, 0)? as usize;
    let (w, h) = dib_size(dib)?;
    let bottom_up = (u32_at(dib, 8)? as i32) > 0;
    let bpp = u16_at(dib, 14)? as usize;
    let compression = u32_at(dib, 16)?;
    if w == 0 || h == 0 || !matches!(bpp, 24 | 32) || !matches!(compression, 0 | 3) {
        return None;
    }
    let colors = u32_at(dib, 32).unwrap_or(0) as usize;
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    let start = header + masks + colors * 4;
    let stride = (w as usize * bpp).div_ceil(32) * 4;
    let end = stride.checked_mul(h as usize)?.checked_add(start)?;
    if dib.len() < end {
        return None;
    }
    let s = (max_w as f32 / w as f32)
        .min(max_h as f32 / h as f32)
        .min(1.0);
    let (tw, th) = (
        ((w as f32 * s).round() as u32).max(1),
        ((h as f32 * s).round() as u32).max(1),
    );
    let px = &dib[start..];
    let opaque = bpp == 24
        || (0..h as usize).all(|y| {
            px[y * stride..y * stride + w as usize * 4]
                .iter()
                .skip(3)
                .step_by(4)
                .all(|&a| a == 0)
        });
    let mut data = Vec::with_capacity((tw * th * 4) as usize);
    for ty in 0..th {
        let sy = ((ty as f32 + 0.5) / s) as usize;
        let sy = sy.min(h as usize - 1);
        let row = if bottom_up { h as usize - 1 - sy } else { sy };
        for tx in 0..tw {
            let sx = (((tx as f32 + 0.5) / s) as usize).min(w as usize - 1);
            let o = row * stride + sx * bpp / 8;
            let (b, g, r) = (px[o], px[o + 1], px[o + 2]);
            let a = if opaque { 255 } else { px[o + 3] };
            let pm = |c: u8| (c as u16 * a as u16 / 255) as u8;
            data.extend_from_slice(&[pm(b), pm(g), pm(r), a]);
        }
    }
    Some(Pixels {
        width: tw,
        height: th,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bottom-up 32-bit DIB, alpha all zero (as most apps put on the clipboard).
    fn dib(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(&40u32.to_le_bytes());
        d.extend_from_slice(&(w as i32).to_le_bytes());
        d.extend_from_slice(&(h as i32).to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&32u16.to_le_bytes());
        d.extend_from_slice(&[0u8; 24]);
        for _ in 0..w * h {
            d.extend_from_slice(&[color[0], color[1], color[2], 0]);
        }
        d
    }

    #[test]
    fn dedupes_pins_and_trims() {
        let mut h = History::new();
        assert!(h.add(Clip::Text("a".into())));
        assert!(h.add(Clip::Text("b".into())));
        assert!(h.add(Clip::Text("a".into()))); // moves to the top
        let v: Vec<_> = h.view("").iter().map(|i| i.id).collect();
        assert_eq!(v, vec![1, 2]);
        let b = h.view("b")[0].id;
        assert!(h.toggle_pin(b));
        assert_eq!(h.view("")[0].id, b, "pinned first");
        for i in 0..MAX + 5 {
            h.add(Clip::Text(format!("n{i}")));
        }
        assert_eq!(h.view("").len(), MAX + 1, "the pin survives the trim");
        h.clear();
        assert_eq!(h.view("").len(), 1);
    }

    #[test]
    fn pins_round_trip() {
        let mut h = History::new();
        h.add(Clip::Text("line 1\nline 2 \\ end".into()));
        let id = h.view("")[0].id;
        h.toggle_pin(id);
        let saved = h.pins_text();
        let mut g = History::new();
        g.load_pins(&saved);
        match &g.view("")[0].content {
            Content::Text(t) => assert_eq!(t, "line 1\nline 2 \\ end"),
            Content::Image { .. } => panic!("text expected"),
        }
        assert!(g.view("")[0].pinned);
    }

    #[test]
    fn decodes_and_scales_pictures() {
        let d = dib(400, 100, [10, 20, 30]);
        assert_eq!(dib_size(&d), Some((400, 100)));
        let p = decode_dib(&d, 200, 200).expect("decodes");
        assert_eq!((p.width, p.height), (200, 50));
        assert_eq!(&p.data[..4], &[10, 20, 30, 255]);
        let mut h = History::new();
        h.add(Clip::Dib(d.clone()));
        assert!(!h.add(Clip::Dib(d)), "the same picture is not added twice");
        assert_eq!(h.view("image").len(), 1);
        assert_eq!(h.view("text").len(), 0);
    }

    #[test]
    fn the_oldest_pictures_make_room() {
        let mut h = History::new();
        for n in 0..4 {
            // Too small to be compressed: 40 + 4 * 1000 bytes.
            h.add(Clip::Dib(dib(100, 10, [n, 0, 0])));
            h.add(Clip::Text(format!("text {n}")));
        }
        let pictures = |h: &History| h.view("image").len();
        h.keep_within(4 * 4040);
        assert_eq!(pictures(&h), 4);
        h.keep_within(2 * 4040);
        assert_eq!(pictures(&h), 2);
        h.keep_within(1);
        assert_eq!(pictures(&h), 1, "the newest stays");
        let Content::Image { dib: last, .. } = &h.view("image")[0].content else {
            panic!("picture expected");
        };
        assert_eq!(last.bytes().unwrap().as_slice(), dib(100, 10, [3, 0, 0]));
        assert_eq!(h.view("text").len(), 4, "texts are not pictures");
    }

    #[test]
    fn long_texts_make_room_too() {
        let mut h = History::new();
        for n in 0..30 {
            h.add(Clip::Text(format!("{n}").repeat(8 << 20)));
            h.add(Clip::Text(format!("short {n}")));
        }
        let all: usize = h
            .items
            .iter()
            .map(|i| match &i.content {
                Content::Text(t) => t.len(),
                Content::Image { .. } => 0,
            })
            .sum();
        assert!(all <= MAX_BYTES + LONG, "{all}");
        assert!(h.view("29").len() >= 2, "the newest stays");
    }

    /// As large as its header can say, and a header that is cut short.
    #[test]
    fn pictures_that_lie_are_not_read() {
        let mut d = dib(2, 2, [1, 2, 3]);
        assert!(decode_dib(&d, 100, 100).is_some());
        for at in [4, 8] {
            d[at..at + 4].copy_from_slice(&i32::MIN.to_le_bytes());
        }
        assert!(decode_dib(&d, 100, 100).is_none());
        for n in 0..56 {
            assert!(decode_dib(&d[..n], 100, 100).is_none());
        }
    }

    #[test]
    fn pictures_are_kept_small_and_come_back_whole() {
        let d = dib(640, 360, [200, 10, 20]);
        let mut h = History::new();
        h.add(Clip::Dib(d.clone()));
        let Content::Image { dib: kept, .. } = &h.view("")[0].content else {
            panic!("picture expected");
        };
        let kept = kept.clone();
        let packed = |p: &Picture| match &*p.stored.lock().unwrap() {
            Stored::Plain(_) => None,
            Stored::Packed(p) => Some(p.len()),
        };
        let start = Instant::now();
        while packed(&kept).is_none() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(packed(&kept).is_some_and(|n| n < d.len() / 10));
        assert_eq!(kept.bytes().unwrap().as_slice(), d.as_slice());
        assert!(!h.add(Clip::Dib(d)), "still the same picture");
        assert!(
            h.add(Clip::Dib(dib(640, 360, [200, 10, 21]))),
            "another of the same size"
        );
    }
}
