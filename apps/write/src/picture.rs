//! Pictures in the text, as WordPad had them: each is one character (U+FFFC) whose look
//! carries the picture, so it is selected, cut, copied, deleted and taken back as a letter is.
//! What is kept is the file's own bytes (PNG or JPEG as they were; what Write can't show, such
//! as a Windows metafile, as it came, to be written back the same), and how large it is shown.

use std::sync::Arc;

/// The character a picture stands in.
pub const OBJECT: char = '\u{FFFC}';
pub const OBJECT_STR: &str = "\u{FFFC}";

/// Twips (twentieths of a point) in a pixel at 96 per inch.
const TWIPS_PER_PX: i32 = 15;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    Png,
    Jpeg,
    /// What the RTF words say it is (`\wmetafile8`, `\emfblip`, `\dibitmap0\wbmwidthbytes4`
    /// ...), written back as they came.
    Kept(Arc<str>),
}

#[derive(Clone, Debug)]
pub struct Picture {
    /// The file: PNG or JPEG, or what [`Kind::Kept`] says.
    pub data: Arc<[u8]>,
    pub kind: Kind,
    /// Its own size as the file says it (`\picw`, `\pich`): pixels, or for metafiles
    /// hundredths of a millimetre.
    pub own: (i32, i32),
    /// How large it is at 100 %, in twips.
    pub goal: (i32, i32),
    /// The percent of that it is shown at.
    pub scale: (u16, u16),
}

impl PartialEq for Picture {
    fn eq(&self, o: &Self) -> bool {
        self.kind == o.kind
            && self.own == o.own
            && self.goal == o.goal
            && self.scale == o.scale
            && (Arc::ptr_eq(&self.data, &o.data) || self.data == o.data)
    }
}

/// So that `Arc`s of the same picture are told equal without looking at their bytes.
impl Eq for Picture {}

/// The most a picture is made larger or smaller to, in percent.
pub const MOST_SCALE: u16 = 1000;
/// The largest a picture is in twips either way (22 inches).
const MOST_TWIPS: i32 = 31_680;

impl Picture {
    /// A PNG or JPEG file's bytes, shown as large as its pixels are at 96 per inch, and no
    /// wider than `room` twips.
    pub fn of(data: Vec<u8>, room: i32) -> Option<Self> {
        let (kind, (w, h)) = measure(&data)?;
        let px = (w as i32, h as i32);
        let goal = (px.0 * TWIPS_PER_PX, px.1 * TWIPS_PER_PX);
        let mut p = Self {
            data: data.into(),
            kind,
            own: px,
            goal: (
                goal.0.clamp(1, MOST_TWIPS * 10),
                goal.1.clamp(1, MOST_TWIPS * 10),
            ),
            scale: (100, 100),
        };
        let (w, _) = p.size();
        if w > room && room > 0 {
            p = p.width(room);
        }
        Some(p)
    }

    /// How large it is shown, in twips.
    pub fn size(&self) -> (i32, i32) {
        let s = |g: i32, s: u16| (g as i64 * i64::from(s) / 100).clamp(1, MOST_TWIPS as i64) as i32;
        (s(self.goal.0, self.scale.0), s(self.goal.1, self.scale.1))
    }

    /// The same picture shown `w` twips wide, as high as goes with that.
    pub fn width(&self, w: i32) -> Self {
        let percent = |part: f64| (part * 100.0).round().clamp(1.0, f64::from(MOST_SCALE)) as u16;
        let x = w as f64 / self.goal.0.max(1) as f64;
        // The height keeps to the width as it is shown now.
        let (sw, sh) = (f64::from(self.scale.0), f64::from(self.scale.1));
        let y = x * sh / sw.max(1.0);
        Self {
            scale: (percent(x), percent(y)),
            ..self.clone()
        }
    }

    /// Whether Write shows it, or only a box where it is.
    pub fn shown(&self) -> bool {
        match &self.kind {
            Kind::Png | Kind::Jpeg => true,
            Kind::Kept(words) => ["\\dibitmap", "\\wmetafile", "\\emfblip"]
                .iter()
                .any(|k| words.starts_with(k)),
        }
    }
}

/// What a file is (PNG or JPEG), and how many pixels it has across and down.
pub fn measure(b: &[u8]) -> Option<(Kind, (u32, u32))> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") && b.get(12..16) == Some(b"IHDR") {
        let n = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
        let (w, h) = (n(16)?, n(20)?);
        return (w > 0 && h > 0).then_some((Kind::Png, (w, h)));
    }
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    // The markers, up to the one that says how large the frame is.
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let m = b[i + 1];
        match m {
            // Filling.
            0xFF => i += 1,
            0x01 | 0xD0..=0xD9 => i += 2,
            _ => {
                let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
                let frame = matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC);
                if frame {
                    let s = b.get(i + 5..i + 9)?;
                    let h = u32::from(u16::from_be_bytes([s[0], s[1]]));
                    let w = u32::from(u16::from_be_bytes([s[2], s[3]]));
                    return (w > 0 && h > 0).then_some((Kind::Jpeg, (w, h)));
                }
                if len < 2 {
                    return None;
                }
                i += 2 + len;
            }
        }
    }
    None
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PNG of a size (only its start: enough to be measured).
    pub fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 1, 2, 3, 4]);
        b
    }

    /// A JPEG's start, with something before its frame.
    pub fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xFF, 0xC2, 0, 11, 8,
        ];
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend([3, 1, 0x22, 0]);
        b
    }

    #[test]
    fn measured() {
        assert_eq!(measure(&png(640, 480)), Some((Kind::Png, (640, 480))));
        assert_eq!(measure(&jpeg(300, 200)), Some((Kind::Jpeg, (300, 200))));
        assert_eq!(measure(&png(0, 4)), None);
        for n in 0..jpeg(3, 2).len() {
            let _ = measure(&jpeg(3, 2)[..n]);
            let _ = measure(&png(3, 2)[..n]);
        }
        assert_eq!(measure(b"GIF89a"), None);
        assert_eq!(measure(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), None);
    }

    #[test]
    fn sizes() {
        let p = Picture::of(png(100, 50), 9000).unwrap();
        assert_eq!((p.goal, p.size()), ((1500, 750), (1500, 750)));
        // Wider than the page: as wide as it, the height going with it.
        let p = Picture::of(png(1000, 500), 9000).unwrap();
        assert_eq!(p.size(), (9000, 4500));
        assert_eq!(p.scale, (60, 60));
        let q = p.width(3000);
        assert_eq!((q.scale, q.size()), ((20, 20), (3000, 1500)));
        assert!(q != p && q.data.as_ptr() == p.data.as_ptr());
        // Stretched one way before: it stays so.
        let mut s = p.clone();
        s.scale = (50, 100);
        assert_eq!(s.width(1500).scale, (10, 20));
        assert_eq!(p.width(-5).scale.0, 1);
    }
}
