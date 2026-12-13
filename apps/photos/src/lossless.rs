//! Turning a JPEG without encoding it again, as Windows Photo Viewer did: only the photo's own
//! note of which way is up (EXIF orientation, tag 274) changes; the compressed picture is not
//! touched, so turning it any number of times loses nothing.
//!
//! - EXIF 2.32 (CIPA DC-008), 4.6.2 and 4.6.4: the APP1 segment, the TIFF structure in it and
//!   the Orientation tag.
//! - <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-photo-orientation>
//!   (what Windows reads: the same tag, else XMP's `tiff:Orientation`).

use crow_render::Orientation;

const SOI: [u8; 2] = [0xFF, 0xD8];
const APP0: u8 = 0xE0;
const APP1: u8 = 0xE1;
const APP2: u8 = 0xE2;
const SOS: u8 = 0xDA;
const EOI: u8 = 0xD9;
const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const ORIENTATION: u16 = 0x0112;
const SHORT: u16 = 3;

/// The EXIF orientation of a picture shown with orientation `v`, then turned `turns` quarter
/// turns clockwise.
pub fn turned(v: u16, turns: u8) -> u16 {
    let want = Orientation::from_exif(u32::from(v)).turned(turns % 4);
    (1..=8)
        .find(|&o| Orientation::from_exif(u32::from(o)) == want)
        .unwrap_or(1)
}

/// A segment before the picture's data: its marker, and where its contents are.
#[derive(Clone, Debug)]
struct Segment {
    marker: u8,
    /// Where its marker begins.
    at: usize,
    /// Its contents (after the length).
    data: std::ops::Range<usize>,
}

/// The segments in front of the compressed picture, or `None` if it isn't a JPEG.
fn segments(b: &[u8]) -> Option<Vec<Segment>> {
    if !b.starts_with(&SOI) {
        return None;
    }
    let mut v = Vec::new();
    let mut i = 2;
    loop {
        if *b.get(i)? != 0xFF {
            return None;
        }
        // Fill bytes.
        while *b.get(i + 1)? == 0xFF {
            i += 1;
        }
        let marker = b[i + 1];
        match marker {
            SOS => return Some(v),
            EOI => return None,
            // Markers without contents.
            0x01 | 0xD0..=0xD7 => {
                i += 2;
                continue;
            }
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]));
        if len < 2 || i + 2 + len > b.len() {
            return None;
        }
        v.push(Segment {
            marker,
            at: i,
            data: i + 4..i + 2 + len,
        });
        i += 2 + len;
    }
}

/// Numbers in a TIFF structure, in its byte order.
#[derive(Clone, Copy)]
struct Order(bool);

impl Order {
    fn u16(self, b: &[u8], at: usize) -> Option<u16> {
        let x = [*b.get(at)?, *b.get(at + 1)?];
        Some(if self.0 {
            u16::from_le_bytes(x)
        } else {
            u16::from_be_bytes(x)
        })
    }

    fn u32(self, b: &[u8], at: usize) -> Option<u32> {
        let x: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        Some(if self.0 {
            u32::from_le_bytes(x)
        } else {
            u32::from_be_bytes(x)
        })
    }

    fn put16(self, v: u16) -> [u8; 2] {
        if self.0 {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    }

    fn put32(self, v: u32) -> [u8; 4] {
        if self.0 {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    }
}

/// The first directory of an EXIF block (`tiff`: what follows `Exif\0\0`): its byte order,
/// where it is, and how many entries it has.
fn first_directory(tiff: &[u8]) -> Option<(Order, usize, usize)> {
    let order = match tiff.get(..2)? {
        b"II" => Order(true),
        b"MM" => Order(false),
        _ => return None,
    };
    if order.u16(tiff, 2)? != 42 {
        return None;
    }
    let at = order.u32(tiff, 4)? as usize;
    let n = usize::from(order.u16(tiff, at)?);
    // The entries, and the next directory's place after them.
    tiff.get(at..at + 2 + 12 * n + 4)?;
    Some((order, at, n))
}

/// Where the value of the Orientation tag is in an EXIF block, and the value.
fn orientation_in(tiff: &[u8]) -> Option<(usize, u16)> {
    let (order, at, n) = first_directory(tiff)?;
    (0..n).map(|k| at + 2 + 12 * k).find_map(|e| {
        let ours = order.u16(tiff, e)? == ORIENTATION
            && order.u16(tiff, e + 2)? == SHORT
            && order.u32(tiff, e + 4)? == 1;
        if !ours {
            return None;
        }
        Some((e + 8, order.u16(tiff, e + 8)?))
    })
}

/// The Orientation tag's value where it is of another type than SHORT (a LONG, as some
/// programs write it), which can't be changed in place.
fn other_orientation(tiff: &[u8]) -> Option<u16> {
    let (order, at, n) = first_directory(tiff)?;
    (0..n).map(|k| at + 2 + 12 * k).find_map(|e| {
        let ours = order.u16(tiff, e)? == ORIENTATION
            && order.u16(tiff, e + 2)? == 4
            && order.u32(tiff, e + 4)? == 1;
        if !ours {
            return None;
        }
        u16::try_from(order.u32(tiff, e + 8)?).ok()
    })
}

/// The block with its first directory again at its end, with an Orientation tag in it, or
/// `None` if it can't be read.
fn with_orientation(tiff: &[u8], v: u16) -> Option<Vec<u8>> {
    let (order, at, n) = first_directory(tiff)?;
    let mut out = tiff.to_vec();
    if out.len() % 2 == 1 {
        out.push(0); // directories begin on an even place
    }
    let new_at = u32::try_from(out.len()).ok()?;
    let entry = |k: usize| &tiff[at + 2 + 12 * k..at + 14 + 12 * k];
    let mut ours = [0u8; 12];
    ours[..2].copy_from_slice(&order.put16(ORIENTATION));
    ours[2..4].copy_from_slice(&order.put16(SHORT));
    ours[4..8].copy_from_slice(&order.put32(1));
    ours[8..10].copy_from_slice(&order.put16(v));
    // In the order of their tags, in place of one that is there of another type (a LONG, or
    // more than one value), which can't be changed where it is: a tag is there only once.
    let tag = |k: usize| order.u16(entry(k), 0).unwrap_or(0);
    let others: Vec<usize> = (0..n).filter(|&k| tag(k) != ORIENTATION).collect();
    let before = others.iter().take_while(|&&k| tag(k) < ORIENTATION).count();
    out.extend_from_slice(&order.put16(u16::try_from(others.len() + 1).ok()?));
    for &k in &others[..before] {
        out.extend_from_slice(entry(k));
    }
    out.extend_from_slice(&ours);
    for &k in &others[before..] {
        out.extend_from_slice(entry(k));
    }
    let next = &tiff[at + 2 + 12 * n..at + 6 + 12 * n];
    out.extend_from_slice(next);
    out[4..8].copy_from_slice(&order.put32(new_at));
    Some(out)
}

/// Where XMP says which way is up (`tiff:Orientation="6"` or `<tiff:Orientation>6<`), and
/// the value.
fn xmp_orientation(xmp: &[u8]) -> Option<(usize, u16)> {
    let name = b"tiff:Orientation";
    let at = xmp.windows(name.len()).position(|w| w == name)? + name.len();
    let skip = match xmp.get(at..at + 2)? {
        [b'=', b'"' | b'\''] => 2,
        [b'>', _] => 1,
        _ => return None,
    };
    let digit = *xmp.get(at + skip)?;
    let after = *xmp.get(at + skip + 1)?;
    let one = (b'1'..=b'8').contains(&digit) && !after.is_ascii_digit();
    one.then_some((at + skip, u16::from(digit - b'0')))
}

/// Why a JPEG could not be turned without encoding it again.
#[derive(Debug, PartialEq, Eq)]
pub enum Cannot {
    /// It isn't a JPEG that can be read.
    NotJpeg,
    /// What says which way is up would have to grow, and the file has more pictures in it
    /// whose places would then be wrong (MPF).
    Pictures,
    /// It would grow past what a segment holds.
    TooLarge,
}

/// The JPEG `b`, turned `turns` quarter turns clockwise from how it is shown.
pub fn turn(b: &[u8], turns: u8) -> Result<Vec<u8>, Cannot> {
    let segs = segments(b).ok_or(Cannot::NotJpeg)?;
    let is = |s: &Segment, marker: u8, head: &[u8]| {
        s.marker == marker && b[s.data.clone()].starts_with(head)
    };
    let exif = segs.iter().find(|s| is(s, APP1, EXIF));
    let xmp = segs.iter().find(|s| is(s, APP1, XMP));
    let tiff = exif.map(|s| s.data.start + EXIF.len()..s.data.end);
    let in_exif = tiff
        .clone()
        .and_then(|t| orientation_in(&b[t.clone()]).map(|(at, v)| (t.start + at, v)));
    let in_xmp =
        xmp.and_then(|s| xmp_orientation(&b[s.data.clone()]).map(|(at, v)| (s.data.start + at, v)));
    let in_long = tiff.clone().and_then(|t| other_orientation(&b[t]));
    // What Windows reads: EXIF first.
    let now = (in_exif.map(|(_, v)| v))
        .or(in_long)
        .or(in_xmp.map(|(_, v)| v))
        .unwrap_or(1);
    let new = turned(now, turns);
    let mut out = b.to_vec();
    if let Some((at, _)) = in_xmp {
        out[at] = b'0' + new as u8;
    }
    if let Some((at, _)) = in_exif {
        let order = Order(b[at - 8..at - 6] == ORIENTATION.to_le_bytes());
        out[at..at + 2].copy_from_slice(&order.put16(new));
        return Ok(out);
    }
    // The tag is not there: the segment grows.
    if segs.iter().any(|s| is(s, APP2, b"MPF\0")) {
        return Err(Cannot::Pictures);
    }
    let (at, end, contents) = match (exif, tiff) {
        (Some(s), Some(t)) => {
            let tiff = with_orientation(&b[t], new).ok_or(Cannot::NotJpeg)?;
            (s.at, s.data.end, [EXIF, &tiff].concat())
        }
        _ => {
            // A block of its own, after JFIF's, which has to come first.
            let at = segs
                .iter()
                .take_while(|s| s.marker == APP0)
                .last()
                .map_or(2, |s| s.data.end);
            (at, at, [EXIF, &only_orientation(new)].concat())
        }
    };
    let len = u16::try_from(contents.len() + 2).map_err(|_| Cannot::TooLarge)?;
    let mut grown = Vec::with_capacity(b.len() + contents.len() + 4);
    grown.extend_from_slice(&out[..at]);
    grown.extend_from_slice(&[0xFF, APP1]);
    grown.extend_from_slice(&len.to_be_bytes());
    grown.extend_from_slice(&contents);
    grown.extend_from_slice(&out[end..]);
    Ok(grown)
}

/// A TIFF structure with nothing but the Orientation tag.
fn only_orientation(v: u16) -> Vec<u8> {
    let mut t = b"MM\0\x2A\0\0\0\x08".to_vec();
    t.extend_from_slice(&1u16.to_be_bytes());
    t.extend_from_slice(&ORIENTATION.to_be_bytes());
    t.extend_from_slice(&SHORT.to_be_bytes());
    t.extend_from_slice(&1u32.to_be_bytes());
    t.extend_from_slice(&v.to_be_bytes());
    t.extend_from_slice(&[0, 0]);
    t.extend_from_slice(&0u32.to_be_bytes());
    t
}

/// Whether a file is a JPEG by its name.
pub fn is_jpeg(p: &std::path::Path) -> bool {
    let ext = p.extension().unwrap_or_default().to_string_lossy();
    ["jpg", "jpeg", "jpe", "jfif"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
}

/// Whether a picture turned by encoding it again is written over itself. Not a JPEG: one that
/// could not be turned without loss (more pictures in it, as phones keep a depth map there,
/// or an EXIF block that is full) would lose quality, and those pictures, for good: it gets a
/// copy.
pub fn turned_over(p: &std::path::Path) -> bool {
    crow_render::can_write(p) && !is_jpeg(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JPEG of segments around a few bytes of "picture".
    fn jpeg(segs: &[(u8, &[u8])]) -> Vec<u8> {
        let mut b = SOI.to_vec();
        for (m, d) in segs {
            b.extend_from_slice(&[0xFF, *m]);
            b.extend_from_slice(&(d.len() as u16 + 2).to_be_bytes());
            b.extend_from_slice(d);
        }
        b.extend_from_slice(&[0xFF, SOS, 0, 4, 1, 2, 0x55, 0xFF, 0x00, 0x66, 0xFF, EOI]);
        b
    }

    /// The picture data: everything from the start of scan on.
    fn scan(b: &[u8]) -> &[u8] {
        let at = b.windows(2).position(|w| w == [0xFF, SOS]).unwrap();
        &b[at..]
    }

    fn has(b: &[u8], what: &[u8]) -> bool {
        b.windows(what.len()).any(|w| w == what)
    }

    fn exif_of(b: &[u8]) -> u16 {
        let s = segments(b).unwrap();
        let s = s
            .iter()
            .find(|s| s.marker == APP1 && b[s.data.clone()].starts_with(EXIF))
            .unwrap();
        orientation_in(&b[s.data.start + 6..s.data.end]).unwrap().1
    }

    /// A little-endian EXIF block with a Make tag (its text elsewhere) and maybe Orientation.
    fn little(orientation: Option<u16>) -> Vec<u8> {
        let mut t = b"II\x2A\0\x08\0\0\0".to_vec();
        let n: u16 = if orientation.is_some() { 2 } else { 1 };
        t.extend_from_slice(&n.to_le_bytes());
        let text_at = 8 + 2 + 12 * u32::from(n) + 4;
        // Make, ASCII, 6 bytes, elsewhere.
        t.extend_from_slice(&0x010Fu16.to_le_bytes());
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&6u32.to_le_bytes());
        t.extend_from_slice(&text_at.to_le_bytes());
        if let Some(v) = orientation {
            t.extend_from_slice(&ORIENTATION.to_le_bytes());
            t.extend_from_slice(&SHORT.to_le_bytes());
            t.extend_from_slice(&1u32.to_le_bytes());
            t.extend_from_slice(&v.to_le_bytes());
            t.extend_from_slice(&[0, 0]);
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(b"Crow!\0");
        [EXIF, &t].concat()
    }

    #[test]
    fn turns_add_up_and_mirrors_stay_mirrored() {
        assert_eq!(turned(1, 1), 6);
        assert_eq!(turned(6, 1), 3);
        assert_eq!(turned(3, 1), 8);
        assert_eq!(turned(8, 1), 1);
        assert_eq!(turned(1, 3), 8);
        for v in 1..=8 {
            assert_eq!(turned(v, 0), v);
            assert_eq!(turned(turned(v, 1), 3), v);
            let mirrored = |o: u16| matches!(o, 2 | 4 | 5 | 7);
            assert_eq!(mirrored(turned(v, 1)), mirrored(v), "{v}");
        }
        // Damaged values are upright.
        assert_eq!(turned(0, 1), 6);
        assert_eq!(turned(99, 2), 3);
    }

    #[test]
    fn the_tag_that_is_there_changes_and_nothing_else() {
        let b = jpeg(&[(APP1, &little(Some(6))), (0xDB, &[0; 5])]);
        let t = turn(&b, 1).unwrap();
        assert_eq!(t.len(), b.len());
        assert_eq!(exif_of(&t), 3);
        let differs = b.iter().zip(&t).filter(|(a, b)| a != b).count();
        assert_eq!(differs, 1);
        assert_eq!(exif_of(&turn(&t, 3).unwrap()), 6);
    }

    #[test]
    fn a_jpeg_without_exif_gets_it_after_jfif() {
        let jfif: &[u8] = b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
        let b = jpeg(&[(APP0, jfif), (0xDB, &[1; 4])]);
        let t = turn(&b, 1).unwrap();
        let s = segments(&t).unwrap();
        assert_eq!(s[0].marker, APP0);
        assert_eq!(s[1].marker, APP1);
        assert_eq!(s[2].marker, 0xDB);
        assert_eq!(exif_of(&t), 6);
        assert_eq!(scan(&t), scan(&b));
        // And with nothing in front.
        let b = jpeg(&[(0xDB, &[1; 4])]);
        let t = turn(&b, 2).unwrap();
        assert_eq!(segments(&t).unwrap()[0].marker, APP1);
        assert_eq!(exif_of(&t), 3);
    }

    #[test]
    fn exif_without_the_tag_gets_it_and_keeps_the_rest() {
        let b = jpeg(&[(APP1, &little(None))]);
        let t = turn(&b, 3).unwrap();
        assert_eq!(exif_of(&t), 8);
        assert_eq!(scan(&t), scan(&b));
        // The Make tag still finds its text.
        let s = segments(&t).unwrap()[0].clone();
        let tiff = &t[s.data.start + 6..s.data.end];
        let (order, at, n) = first_directory(tiff).unwrap();
        assert_eq!(n, 2);
        assert_eq!(order.u16(tiff, at + 2), Some(0x010F));
        let text = order.u32(tiff, at + 2 + 8).unwrap() as usize;
        assert_eq!(&tiff[text..text + 5], b"Crow!");
        assert_eq!(order.u16(tiff, at + 2 + 12), Some(ORIENTATION));
    }

    /// An Orientation of another type (a LONG, as some programs write it) is replaced, not
    /// joined by a second one.
    #[test]
    fn a_long_orientation_is_replaced() {
        let mut t = b"II\x2A\0\x08\0\0\0".to_vec();
        t.extend_from_slice(&2u16.to_le_bytes());
        for (tag, kind, v) in [(0x0100u16, 4u16, 640u32), (ORIENTATION, 4, 6)] {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&kind.to_le_bytes());
            t.extend_from_slice(&1u32.to_le_bytes());
            t.extend_from_slice(&v.to_le_bytes());
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        let b = jpeg(&[(APP1, &[EXIF, &t].concat())]);
        let out = turn(&b, 1).unwrap();
        assert_eq!(exif_of(&out), 3);
        let s = segments(&out).unwrap()[0].clone();
        let tiff = &out[s.data.start + 6..s.data.end];
        let (order, at, n) = first_directory(tiff).unwrap();
        let tags: Vec<u16> = (0..n)
            .map(|k| order.u16(tiff, at + 2 + 12 * k).unwrap())
            .collect();
        assert_eq!(tags, [0x0100, ORIENTATION]);
        assert_eq!(scan(&out), scan(&b));
    }

    #[test]
    fn xmp_says_the_same() {
        let xmp = [XMP, b"<x tiff:Orientation=\"6\" a='1'/>"].concat();
        let b = jpeg(&[(APP1, &little(Some(6))), (APP1, &xmp)]);
        let t = turn(&b, 1).unwrap();
        assert!(has(&t, b"tiff:Orientation=\"3\""));
        assert_eq!(exif_of(&t), 3);
        // Only XMP: it is what was shown.
        let xmp = [XMP, b"<tiff:Orientation>8</tiff:Orientation>"].concat();
        let b = jpeg(&[(APP1, &xmp)]);
        let t = turn(&b, 1).unwrap();
        assert_eq!(exif_of(&t), 1);
        assert!(has(&t, b"tiff:Orientation>1<"));
    }

    #[test]
    fn what_cannot_be_turned_so_says_why() {
        assert_eq!(turn(b"not a picture", 1), Err(Cannot::NotJpeg));
        assert_eq!(
            turn(&[0xFF, 0xD8, 0xFF, 0xE1, 0xFF], 1),
            Err(Cannot::NotJpeg)
        );
        let mpf = jpeg(&[(APP2, b"MPF\0II*\0")]);
        assert_eq!(turn(&mpf, 1), Err(Cannot::Pictures));
        // Then it is turned into a copy, not over itself.
        assert!(!turned_over(std::path::Path::new(r"C:\a\b.JPG")));
        assert!(turned_over(std::path::Path::new(r"C:\a\b.png")));
        // With the tag there, the other pictures' places stay right.
        let mpf = jpeg(&[(APP1, &little(Some(1))), (APP2, b"MPF\0II*\0")]);
        assert_eq!(exif_of(&turn(&mpf, 1).unwrap()), 6);
        // Damaged blocks are not read past their ends.
        let mut bad = little(Some(6));
        bad.truncate(20);
        let _ = turn(&jpeg(&[(APP1, &bad)]), 1);
    }

    #[test]
    fn windows_shows_it_turned() {
        let _com = crow_win32::com::init_mta();
        let dir = std::env::temp_dir().join(format!("crow-lossless-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        let r = crow_render::Renderer::new().unwrap();
        let px = crow_render::Pixels {
            width: 48,
            height: 16,
            data: (0..48 * 16)
                .flat_map(|i| [(i % 48 * 5) as u8, 60, 200, 255])
                .collect(),
        };
        r.save(&px, &p.to_string_lossy()).unwrap();
        let b = std::fs::read(&p).unwrap();
        let mut now = b.clone();
        for (turns, size) in [(1, (16, 48)), (1, (48, 16)), (3, (16, 48))] {
            now = turn(&now, turns).unwrap();
            std::fs::write(&p, &now).unwrap();
            let shown = r
                .decode_photo(&p.to_string_lossy(), (1000, 1000), 0)
                .unwrap();
            assert_eq!(shown.full, size);
            assert_eq!(scan(&now), scan(&b), "the picture itself is untouched");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
