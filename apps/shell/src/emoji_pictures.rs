//! Pictures of the emoji for the picker, drawn once in a process of their own.
//!
//! Windows 11's emoji are drawn from layers of gradients: a page of them takes a quarter of a
//! second, and leaves nearly 60 MB in the process for good. So the dock starts itself as
//! `crowshell --emoji <dpi> <index>...` when the picker first opens. It draws every emoji in
//! both sizes, the ones named first, and sends the pictures through its standard output (in
//! `app_list`'s format) as they are ready. The picker then only copies pixels. While it is
//! closed, the pictures are kept compressed (about 1 MB).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crow_render::{Align, Canvas, Image, Pixels, Rect, Renderer, WEIGHT_NORMAL};
use crow_theme::TEXT;
use crow_win32::compress;
use crow_win32::shell::{AppEntry, Bgra};
use crow_win32::{Win, dpi};

use crate::app_list;
use crate::emoji_data::{CATEGORIES, EMOJI};

pub const HELPER: &str = "--emoji";
pub const FONT: &str = "Segoe UI Emoji";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Size {
    /// In the list.
    Cell,
    /// On the tabs and in the footer.
    Small,
}

impl Size {
    /// Font size, DIPs.
    pub const fn font(self) -> f32 {
        match self {
            Size::Cell => 23.0,
            Size::Small => 16.0,
        }
    }

    /// Width and height of the picture, with room around the emoji, at `d` DPI.
    fn side(self, d: u32) -> u32 {
        let dips = match self {
            Size::Cell => 46.0,
            Size::Small => 32.0,
        };
        dpi::to_px(dips, d).max(1) as u32
    }
}

/// A picture is known by its emoji's index and its size.
type Key = (usize, Size);

/// What could be drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drawn {
    Yes,
    /// It is on its way: draw nothing.
    Soon,
    /// It will not come: draw the text.
    No,
}

pub struct Pictures {
    dpi: u32,
    from_helper: Receiver<(Key, Bgra)>,
    done: bool,
    /// All pictures' pixels, one after another; `packed` instead while the picker is closed.
    pixels: Vec<u8>,
    packed: Option<Vec<u8>>,
    have: Vec<bool>,
    images: RefCell<HashMap<Key, Image>>,
}

/// Which picture of the sheet `key` is.
fn slot((i, size): Key) -> usize {
    i + match size {
        Size::Cell => 0,
        Size::Small => EMOJI.len(),
    }
}

fn bytes(size: Size, d: u32) -> usize {
    let side = size.side(d) as usize;
    side * side * 4
}

/// Where the pixels of `key` are in the sheet.
fn place(key: Key, d: u32) -> core::ops::Range<usize> {
    let (i, size) = key;
    let len = bytes(size, d);
    let start = match size {
        Size::Cell => i * len,
        Size::Small => EMOJI.len() * bytes(Size::Cell, d) + i * len,
    };
    start..start + len
}

impl Pictures {
    /// Starts the helper; `msg` is posted to `win` when some of them are there.
    pub fn start(win: Win, msg: u32, d: u32, first: &[usize]) -> Self {
        let mut args = vec![HELPER.to_string(), d.to_string()];
        args.extend(first.iter().map(usize::to_string));
        let (tx, from_helper) = channel();
        let spawned = std::thread::Builder::new()
            .name("emoji".into())
            .spawn(move || {
                let mut n = 0;
                let r = app_list::from_helper(&args, |a| {
                    if let (Some(key), Some(icon)) = (parse(&a.parsing), a.icon)
                        && tx.send((key, icon)).is_ok()
                    {
                        n += 1;
                        if n % BATCH == 0 {
                            win.post(msg, 0, 0);
                        }
                    }
                });
                if let Err(e) = r {
                    eprintln!("emoji: {e}");
                }
                drop(tx); // closed: that was all
                win.post(msg, 0, 0);
            });
        if let Err(e) = spawned {
            eprintln!("emoji: {e}");
        }
        Self::new(d, from_helper)
    }

    /// All of them, waiting for the helper (for snapshots).
    pub fn all(d: u32) -> Self {
        let (tx, from_helper) = channel();
        let args = [HELPER.to_string(), d.to_string()];
        let r = app_list::from_helper(&args, |a| {
            if let (Some(key), Some(icon)) = (parse(&a.parsing), a.icon) {
                let _ = tx.send((key, icon));
            }
        });
        if let Err(e) = r {
            eprintln!("emoji: {e}");
        }
        drop(tx);
        let mut p = Self::new(d, from_helper);
        p.take();
        p
    }

    fn new(d: u32, from_helper: Receiver<(Key, Bgra)>) -> Self {
        Self {
            dpi: d,
            from_helper,
            done: false,
            pixels: vec![0; place((EMOJI.len() - 1, Size::Small), d).end],
            packed: None,
            have: vec![false; EMOJI.len() * 2],
            images: Default::default(),
        }
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    /// Takes what the helper sent. Returns whether there is something new to draw.
    pub fn take(&mut self) -> bool {
        if self.packed.is_some() {
            return false; // when the picker opens
        }
        let mut new = false;
        loop {
            match self.from_helper.try_recv() {
                Ok((key, b)) => {
                    let side = key.1.side(self.dpi);
                    let at = place(key, self.dpi);
                    if (b.width, b.height) == (side, side) && b.data.len() == at.len() {
                        self.pixels[at].copy_from_slice(&b.data);
                        self.have[slot(key)] = true;
                        new = true;
                    }
                }
                Err(TryRecvError::Empty) => return new,
                Err(TryRecvError::Disconnected) => {
                    new |= !self.done;
                    self.done = true;
                    return new;
                }
            }
        }
    }

    /// The picker opens.
    pub fn open(&mut self) {
        if let Some(p) = self.packed.take() {
            let len = place((EMOJI.len() - 1, Size::Small), self.dpi).end;
            match compress::unpack(&p, len) {
                Some(pixels) => self.pixels = pixels,
                None => {
                    self.pixels = vec![0; len];
                    self.have.fill(false);
                }
            }
        }
        self.take();
    }

    /// The picker closed.
    pub fn close(&mut self) {
        self.images.borrow_mut().clear();
        if self.packed.is_none() {
            self.packed = compress::pack(&self.pixels);
            if self.packed.is_some() {
                self.pixels = Vec::new();
            }
        }
    }

    /// Draws the emoji `i` with its middle at `x`, `y` (DIPs).
    pub fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, key: Key, (x, y): (f32, f32)) -> Drawn {
        if !self.have[slot(key)] {
            return if self.done { Drawn::No } else { Drawn::Soon };
        }
        let d = self.dpi;
        let side = key.1.side(d);
        let mut images = self.images.borrow_mut();
        let image = match images.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let pixels = Pixels {
                    width: side,
                    height: side,
                    data: self.pixels[place(key, d)].to_vec(),
                };
                match r.image_from_pixels(&pixels, d as f32) {
                    Ok(image) => e.insert(image),
                    Err(_) => return Drawn::No,
                }
            }
        };
        // On whole pixels, where it is as sharp as it was drawn.
        let half = side as i32 / 2;
        let at = |v: f32| dpi::to_dips(dpi::to_px(v, d) - half, d);
        let size = dpi::to_dips(side as i32, d);
        c.image(image, Rect::new(at(x), at(y), size, size), 1.0);
        Drawn::Yes
    }
}

/// Pictures drawn, sent and shown at a time.
const BATCH: usize = 32;

fn name(key: Key) -> String {
    match key.1 {
        Size::Cell => format!("c{}", key.0),
        Size::Small => format!("s{}", key.0),
    }
}

fn parse(s: &str) -> Option<Key> {
    let size = match s.chars().next()? {
        'c' => Size::Cell,
        's' => Size::Small,
        _ => return None,
    };
    let i = s.get(1..)?.parse().ok().filter(|i| *i < EMOJI.len())?;
    Some((i, size))
}

/// The emoji on tab `t`, as an index into `EMOJI`.
pub fn of_tab(t: usize) -> Option<usize> {
    EMOJI.iter().position(|e| e.1 == CATEGORIES[t].1)
}

/// The order they are drawn in: what the picker shows when it opens, then the rest.
fn order(first: &[usize]) -> Vec<Key> {
    let first = || first.iter().copied().filter(|i| *i < EMOJI.len());
    let mut keys: Vec<Key> = Vec::with_capacity(EMOJI.len() * 2);
    keys.extend(
        (0..CATEGORIES.len())
            .filter_map(of_tab)
            .map(|i| (i, Size::Small)),
    );
    keys.extend(first().take(1).map(|i| (i, Size::Small)));
    keys.extend(first().map(|i| (i, Size::Cell)));
    keys.extend((0..EMOJI.len()).map(|i| (i, Size::Cell)));
    keys.extend((0..EMOJI.len()).map(|i| (i, Size::Small)));
    let mut seen = std::collections::HashSet::new();
    keys.retain(|k| seen.insert(slot(*k)));
    keys
}

/// `--emoji <dpi> <index>...`: draws and writes the pictures, those first.
pub fn write(d: u32, first: &[usize]) -> crow_win32::Result<i32> {
    use std::io::Write;
    let d = d.clamp(dpi::BASE_DPI / 2, dpi::BASE_DPI * 8);
    let r = Renderer::new()?;
    let cell = r.text_style(FONT, Size::Cell.font(), WEIGHT_NORMAL, Align::Center)?;
    let small = r.text_style(FONT, Size::Small.font(), WEIGHT_NORMAL, Align::Center)?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for chunk in order(first)
        .chunk_by(|a, b| a.1 == b.1)
        .flat_map(|k| k.chunks(BATCH))
    {
        let size = chunk[0].1;
        let side = size.side(d);
        let dips = dpi::to_dips(side as i32, d);
        let style = match size {
            Size::Cell => &cell,
            Size::Small => &small,
        };
        // One above another, so that each is a run of rows.
        let all = r.pixels(side, side * chunk.len() as u32, d, |c| {
            for (n, (i, _)) in chunk.iter().enumerate() {
                let text: Vec<u16> = EMOJI[*i].1.encode_utf16().collect();
                c.text(
                    &text,
                    style,
                    Rect::new(0.0, n as f32 * dips, dips, dips),
                    TEXT,
                );
            }
        })?;
        for (key, data) in chunk.iter().zip(all.data.chunks_exact(bytes(size, d))) {
            let a = AppEntry {
                name: String::new(),
                parsing: name(*key),
                icon: Some(Bgra {
                    width: side,
                    height: side,
                    data: data.to_vec(),
                }),
            };
            if app_list::write(&mut out, &a).is_err() {
                return Ok(1); // nobody is listening any more
            }
        }
        if out.flush().is_err() {
            return Ok(1);
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_has_its_place() {
        for d in [96, 120, 144, 240] {
            let mut end = 0;
            for size in [Size::Cell, Size::Small] {
                for i in 0..EMOJI.len() {
                    let at = place((i, size), d);
                    assert_eq!(at.start, end);
                    end = at.end;
                    assert_eq!(parse(&name((i, size))), Some((i, size)));
                }
            }
        }
        assert_eq!(parse("c99999"), None);
        assert_eq!(parse("x1"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn all_are_drawn_once_and_the_recent_ones_first() {
        let keys = order(&[300, 7, 300, usize::MAX]);
        assert_eq!(keys.len(), EMOJI.len() * 2);
        let at = |k: Key| keys.iter().position(|x| *x == k).unwrap();
        assert!(at((300, Size::Cell)) < at((7, Size::Cell)));
        assert!(at((7, Size::Cell)) < at((0, Size::Cell)));
        for t in 0..CATEGORIES.len() {
            let i = of_tab(t).expect("a tab shows an emoji of the list");
            assert!(at((i, Size::Small)) < at((300, Size::Cell)));
        }
    }
}
