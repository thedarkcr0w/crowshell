//! The pictures of the text as they are drawn. A picture is decoded on a thread of its own
//! (one at a time, the newest wishes first), so that a picture of 20 MB keeps nobody waiting
//! who types; until it is there, a pale box is where it will be.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Canvas, Color, Image, Pixels, Rect, Renderer};
use crow_win32::metafile;

use crate::picture::{Kind, Picture};

/// The most pixels a picture is decoded to either way: enough for a page at 300 %.
const MOST: u32 = 2400;

enum Seen {
    Waiting,
    Ready(Image),
    /// Write can't show it, or it is damaged.
    Not,
}

struct Entry {
    /// Keeps the bytes, so that no other picture gets their address.
    data: Arc<[u8]>,
    seen: Seen,
}

/// What says, from the thread that decodes, that a picture is ready.
pub type Tell = Arc<dyn Fn() + Send + Sync>;

pub struct Shown {
    tell: Option<Tell>,
    seen: RefCell<HashMap<usize, Entry>>,
    /// To be decoded.
    wanted: RefCell<Vec<Arc<Picture>>>,
    busy: bool,
    done: (Sender<Decoded>, Receiver<Decoded>),
}

/// A picture's pixels, by its bytes (which are kept until they are taken, so that no other
/// picture is at their address meanwhile); none says the thread is done.
type Decoded = (Option<Arc<[u8]>>, Option<Pixels>);

fn key(p: &Picture) -> usize {
    p.data.as_ptr() as usize
}

/// A picture's pixels, no more than `most` either way; none when Write can't show it.
pub fn decode(r: &Renderer, p: &Picture, most: u32) -> Option<Pixels> {
    match &p.kind {
        Kind::Png | Kind::Jpeg => r.decode_bytes(&p.data, most).ok(),
        // Made smaller as it is read: a few bytes of it may say gigabytes.
        Kind::Kept(words) if words.starts_with("\\dibitmap") => {
            r.decode_dib_within(&p.data, most).ok()
        }
        Kind::Kept(words) => {
            // A metafile: drawn at twice its size, which is sharp at any zoom one looks at.
            let kind = match words.strip_prefix("\\wmetafile") {
                Some(mode) => metafile::Kind::Windows {
                    mode: mode
                        .split('\\')
                        .next()
                        .and_then(|m| m.parse().ok())
                        .unwrap_or(8),
                    size: p.own,
                },
                None if words.starts_with("\\emfblip") => metafile::Kind::Enhanced,
                None => return None,
            };
            let (w, h) = p.size();
            let px = |t: i32| (t / 15 * 2).max(1) as u32;
            let (w, h) = crow_render::fit_within((px(w), px(h)), (most, most));
            let b = metafile::draw(&p.data, kind, w, h)?;
            Some(Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            })
        }
    }
}

impl Shown {
    /// `tell` says when a picture is ready (the window then takes it); without it, pictures
    /// are decoded where they are drawn.
    pub fn new(tell: Option<Tell>) -> Self {
        Self {
            tell,
            seen: RefCell::new(HashMap::new()),
            wanted: RefCell::new(Vec::new()),
            busy: false,
            done: channel(),
        }
    }

    /// Lets go of every picture (another document).
    pub fn clear(&mut self) {
        self.seen.get_mut().clear();
        self.wanted.get_mut().clear();
    }

    /// Draws a picture into `at`: the picture, a pale box while it is decoded, or a box that
    /// says it can't be shown.
    pub fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, p: &Arc<Picture>, at: Rect) {
        let k = key(p);
        let mut seen = self.seen.borrow_mut();
        let entry = seen.entry(k).or_insert_with(|| {
            let now = match (&self.tell, p.shown()) {
                (_, false) => Seen::Not,
                (Some(_), true) => {
                    self.wanted.borrow_mut().push(p.clone());
                    Seen::Waiting
                }
                (None, true) => match decode(r, p, MOST).and_then(|px| image(r, &px)) {
                    Some(i) => Seen::Ready(i),
                    None => Seen::Not,
                },
            };
            Entry {
                data: p.data.clone(),
                seen: now,
            }
        });
        match &entry.seen {
            Seen::Ready(i) => c.image(i, at, 1.0),
            Seen::Waiting => {
                c.fill_rect(at, Color::rgba(236, 238, 242, 1.0));
            }
            Seen::Not => {
                c.fill_rect(at, Color::rgba(240, 240, 240, 1.0));
                let edge = Color::rgba(160, 160, 166, 1.0);
                c.stroke_round_rect(at.inset(0.5, 0.5), 0.0, edge, 1.0);
                c.line((at.x, at.y), (at.right(), at.bottom()), edge, 1.0);
                c.line((at.right(), at.y), (at.x, at.bottom()), edge, 1.0);
            }
        }
    }

    /// Starts decoding what was wished for while it was drawn.
    pub fn start(&mut self) {
        let Some(tell) = self.tell.clone() else {
            return;
        };
        if self.busy || self.wanted.get_mut().is_empty() {
            return;
        }
        // What was drawn last is wanted most: it is what is looked at.
        let mut all = std::mem::take(self.wanted.get_mut());
        all.reverse();
        let tx = self.done.0.clone();
        self.busy = true;
        let spawned = std::thread::Builder::new()
            .name("pictures".into())
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                let r = Renderer::new().ok();
                for p in all {
                    let px = r.as_ref().and_then(|r| decode(r, &p, MOST));
                    if tx.send((Some(p.data.clone()), px)).is_err() {
                        return;
                    }
                    tell();
                }
                let _ = tx.send((None, None));
                tell();
            });
        if let Err(e) = spawned {
            eprintln!("pictures not decoded: {e}");
            self.busy = false;
        }
    }

    /// Takes what was decoded; whether anything was.
    pub fn take(&mut self, r: &Renderer) -> bool {
        let mut any = false;
        while let Ok((data, px)) = self.done.1.try_recv() {
            let Some(data) = data else {
                self.busy = false;
                continue;
            };
            any = true;
            // Not one of another document's, which went meanwhile.
            let k = data.as_ptr() as usize;
            if let Some(e) = self.seen.get_mut().get_mut(&k)
                && Arc::ptr_eq(&e.data, &data)
            {
                e.seen = match px.and_then(|px| image(r, &px)) {
                    Some(i) => Seen::Ready(i),
                    None => Seen::Not,
                };
            }
        }
        self.start();
        any
    }

    /// A copy of a picture's pixels, as it is shown.
    pub fn pixels(&self, p: &Picture) -> Option<Pixels> {
        match &self.seen.borrow().get(&key(p))?.seen {
            Seen::Ready(i) => i.pixels(),
            _ => None,
        }
    }

    /// Whether a picture is drawn as it is, or only as a box.
    #[cfg(test)]
    pub fn ready(&self, p: &Picture) -> Option<bool> {
        match self.seen.borrow().get(&key(p))?.seen {
            Seen::Waiting => None,
            Seen::Ready(_) => Some(true),
            Seen::Not => Some(false),
        }
    }
}

fn image(r: &Renderer, px: &Pixels) -> Option<Image> {
    r.image_from_pixels(px, 96.0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Windows metafile, as WordPad keeps a picture: a blue box on all of it.
    fn blue_box() -> Vec<u8> {
        let body: Vec<u16> = [
            &[5u16, 0, 0x020B, 0, 0][..],
            &[5, 0, 0x020C, 50, 80],
            &[7, 0, 0x02FC, 0, 0, 0x00FF, 0],
            &[4, 0, 0x012D, 0],
            &[7, 0, 0x041B, 51, 81, 0, 0],
            &[3, 0, 0],
        ]
        .concat();
        let size = 9 + body.len() as u16;
        let head = [1u16, 9, 0x0300, size, 0, 1, 7, 0, 0];
        head.iter()
            .chain(&body)
            .flat_map(|w| w.to_le_bytes())
            .collect()
    }

    /// Each kind Write shows, decoded: PNG, a DIB and a metafile; what it can't is none.
    #[test]
    fn decoded() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let px = Pixels {
            width: 6,
            height: 3,
            data: [0, 200, 0, 255].repeat(18),
        };
        let png = r.encode_picture(&px, "png").unwrap();
        let p = Picture::of(png, 9000).unwrap();
        assert_eq!(decode(&r, &p, 100).unwrap().data, px.data);
        assert_eq!(decode(&r, &p, 2).unwrap().width, 2);
        let wmf = Picture {
            data: blue_box().into(),
            kind: Kind::Kept("\\wmetafile8".into()),
            own: (2117, 1323),
            goal: (1200, 750),
            scale: (100, 100),
        };
        let b = decode(&r, &wmf, 2400).unwrap();
        assert_eq!((b.width, b.height), (160, 100));
        let mid = (50 * 160 + 80) * 4;
        assert_eq!(&b.data[mid..mid + 4], &[255, 0, 0, 255]);
        let bgra = crow_win32::shell::Bgra {
            width: 2,
            height: 1,
            data: vec![1, 2, 3, 255, 4, 5, 6, 255],
        };
        let dib = Picture {
            data: crow_win32::capture::to_dib(&bgra).into(),
            kind: Kind::Kept("\\dibitmap0".into()),
            ..wmf.clone()
        };
        assert_eq!(decode(&r, &dib, 100).unwrap().data, bgra.data);
        let mac = Picture {
            kind: Kind::Kept("\\macpict".into()),
            ..wmf
        };
        assert!(decode(&r, &mac, 100).is_none() && !mac.shown());
    }

    /// A DIB in a document that says it is 20,000 pixels square, in 1 KB (run-length coded):
    /// not read whole (3 GB went to it); one of a size a page has is, as small as it is shown.
    #[test]
    fn a_vast_dib_is_never_in_memory_whole() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let dib = |side: u32| {
            let mut dib = Vec::new();
            for n in [40u32, side, side, 1 | 8 << 16, 1, 0, 0, 0, 0, 0] {
                dib.extend(n.to_le_bytes());
            }
            dib.extend([0u8; 1024]);
            dib.extend([0, 1]);
            Picture {
                data: dib.into(),
                kind: Kind::Kept("\\dibitmap0".into()),
                own: (side as i32, side as i32),
                goal: (300_000, 300_000),
                scale: (100, 100),
            }
        };
        let before = crow_win32::process::current_memory().peak_working_set;
        assert!(decode(&r, &dib(20_000), MOST).is_none());
        let more = crow_win32::process::current_memory().peak_working_set - before;
        assert!(more < 300 << 20, "{} MB more", more >> 20);
        let px = decode(&r, &dib(3000), MOST).unwrap();
        assert_eq!((px.width, px.height), (MOST, MOST));
    }
}
