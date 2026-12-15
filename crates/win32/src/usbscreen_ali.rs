//! 0416:5406, ALi's chip: the `F5` protocol over WinUSB (bulk out 0x02, in 0x81). TRCC speaks
//! it in `ThreadSendDeviceDataALi` (`USBLCDNEW.dll`, read by thermalright-trcc-linux:
//! `doc/PROTOCOL_USBLCDNEW.md`, `_f5.py`), InfoPanel in `DoWinUsbAliProtocol`:
//!
//! - handshake: 1040 bytes, `F5 00 01 00 BC FF B6 C8`, four zeros, 1024 as a number, and
//!   1024 zeros; the answer's first byte names the screen: `0x36` 320 x 240, `0x65` and
//!   `0x66` 320 x 320;
//! - a picture: `F5 01 01 00 BC FF B6 C8`, four zeros, its length, and its RGB565 pixels,
//!   153,600 or 204,800 bytes, in one write; then 16 bytes are read back.
//!
//! Only those two pass [`check`]: byte 1 is 0 (asking) or 1 (a picture); every other value,
//! and every other byte of the header, is refused. The same chip answers as a disk through
//! Windows' storage driver on some coolers (TRCC's `USBLCD.exe`): that is not spoken to.
//!
//! The sources disagree on the byte order of the 320 x 320 ones: InfoPanel sends the low byte
//! first, TRCC (thermalright-trcc-linux's FBL 100 and 101) the high one, which owners of an
//! Elite Vision 360 and a Frozen Warframe 360 Pro saw work (its issue 212): that is taken.

use super::{Format, Hello, Panel, Picture, Refused, Wire, byte};

/// Both packets begin so; byte 1 says which.
const ASK: [u8; 8] = [0xF5, 0x00, 0x01, 0x00, 0xBC, 0xFF, 0xB6, 0xC8];
const PICTURE: [u8; 8] = [0xF5, 0x01, 0x01, 0x00, 0xBC, 0xFF, 0xB6, 0xC8];
pub const HEADER: usize = 16;
/// The answer to the handshake that is read, and to a picture.
pub const REPLY: usize = 1024;
pub const ACK: usize = 16;
/// The pictures: 320 x 320 and 320 x 240, two bytes a pixel.
const SIZES: [usize; 2] = [204_800, 153_600];

/// The handshake.
pub fn handshake() -> Vec<u8> {
    let mut b = vec![0u8; HEADER + REPLY];
    b[..8].copy_from_slice(&ASK);
    b[12..16].copy_from_slice(&(REPLY as u32).to_le_bytes());
    b
}

/// Whether `b` is the handshake or a whole picture; `true`: the handshake.
pub fn check(b: &[u8]) -> Result<bool, Refused> {
    if b.len() < HEADER {
        return Err(Refused::Length(b.len()));
    }
    if (b[0], b[2], b[3]) != (0xF5, 0x01, 0x00) || b[4..8] != ASK[4..8] {
        return Err(Refused::Kind(b[0], b[1]));
    }
    if b[8..12].iter().any(|&x| x != 0) {
        return Err(Refused::Header);
    }
    let len = super::u32_at(b, 12) as usize;
    match b[1] {
        0 => {
            if b.len() != HEADER + REPLY {
                return Err(Refused::Length(b.len()));
            }
            if len != REPLY || b[HEADER..].iter().any(|&x| x != 0) {
                return Err(Refused::Header);
            }
            Ok(true)
        }
        1 => {
            if !SIZES.contains(&len) {
                return Err(Refused::Header);
            }
            if b.len() != HEADER + len {
                return Err(Refused::Length(b.len()));
            }
            Ok(false)
        }
        c => Err(Refused::Command(c)),
    }
}

/// What the answer says (pure): its first byte names the screen (one of the three TRCC
/// accepts: `DCReadWriteAsync.cs:759`), the second InfoPanel calls its sub type, bytes 10 to
/// 13 tell it from others.
pub fn hello(reply: &[u8]) -> Hello {
    Hello {
        wire: Wire::Ali,
        answered: true,
        proper: reply.len() >= 14 && [0x36, 0x65, 0x66].contains(&reply[0]),
        model: byte(reply, 0),
        sub: byte(reply, 1),
        id: super::word(reply, 10),
        ..Hello::default()
    }
}

/// The screens.
pub fn panel(h: &Hello) -> Option<Panel> {
    if !h.proper {
        return None;
    }
    let p = match h.model {
        0x36 => Panel::rgb565("Thermalright screen 320\u{d7}240 (ALi)", 320, 240, false),
        0x65 | 0x66 => Panel::rgb565("Thermalright screen 320\u{d7}320 (ALi)", 320, 320, true),
        _ => return None,
    };
    // TRCC's turn has no SUB arm for these.
    Some(p.turned_for(0))
}

/// A picture as it is sent: the header and its pixels.
pub fn frame(p: &Panel, pic: &Picture) -> Result<Vec<u8>, Refused> {
    if !p.fits(pic) || !matches!(pic.format, Format::Rgb565 { .. }) {
        return Err(Refused::Misfit);
    }
    let mut b = Vec::with_capacity(HEADER + pic.bytes.len());
    b.extend_from_slice(&PICTURE);
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(pic.bytes.len() as u32).to_le_bytes());
    b.extend_from_slice(&pic.bytes);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fake, jpeg};
    use super::super::{Session, Trouble, check as check_any};
    use super::*;

    fn reply(kind: u8) -> Vec<u8> {
        let mut r = vec![0u8; REPLY];
        (r[0], r[1], r[10], r[13]) = (kind, 1, 0x12, 0x34);
        r
    }

    fn picture(p: &Panel) -> Picture {
        let (width, height) = p.wire(true);
        Picture {
            width,
            height,
            format: p.format,
            bytes: vec![0x5A; (width * height * 2) as usize],
        }
    }

    #[test]
    fn the_handshake_and_the_screens() {
        let h = handshake();
        assert_eq!(h.len(), 1040);
        assert_eq!(
            &h[..16],
            &[
                0xF5, 0, 1, 0, 0xBC, 0xFF, 0xB6, 0xC8, 0, 0, 0, 0, 0, 4, 0, 0
            ]
        );
        assert_eq!(check(&h), Ok(true));
        let p = hello(&reply(0x65)).panel().unwrap();
        assert_eq!(
            (p.wire(true), p.format),
            ((320, 320), Format::Rgb565 { big: true })
        );
        assert!(p.untested && p.square());
        // 320 x 240: sent standing, 153,600 bytes.
        let p = hello(&reply(0x36)).panel().unwrap();
        assert_eq!(
            (p.wire(true), p.format),
            ((240, 320), Format::Rgb565 { big: false })
        );
        assert_eq!(hello(&reply(0x36)).turn(), 90);
        for kind in [0, 0x35, 0x64, 0x67, 0xFF] {
            assert_eq!(hello(&reply(kind)).panel(), None, "{kind:#x}");
        }
        assert_eq!(hello(&reply(0x65)[..13]).panel(), None);
    }

    #[test]
    fn pictures_and_nothing_else() {
        for kind in [0x36, 0x65] {
            let p = hello(&reply(kind)).panel().unwrap();
            let f = frame(&p, &picture(&p)).unwrap();
            assert_eq!(
                &f[..12],
                &[0xF5, 1, 1, 0, 0xBC, 0xFF, 0xB6, 0xC8, 0, 0, 0, 0]
            );
            assert_eq!(super::super::u32_at(&f, 12) as usize, f.len() - 16);
            assert_eq!(check(&f), Ok(false));
        }
        let p = hello(&reply(0x65)).panel().unwrap();
        let good = frame(&p, &picture(&p)).unwrap();
        for c in 0..=255u8 {
            let mut f = good.clone();
            f[1] = c;
            // 0 asks, with a picture's length: refused too.
            assert_eq!(check(&f).is_ok(), c == 1, "command {c}");
            let mut h = handshake();
            h[1] = c;
            assert_eq!(check(&h).is_ok(), c == 0, "ask {c}");
            for at in [0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] {
                let mut f = good.clone();
                f[at] = c;
                assert_eq!(check(&f).is_ok(), c == good[at], "byte {at} = {c}");
            }
        }
        // Other lengths, a JPEG, pictures not of the screen, a handshake with more in it.
        assert!(check(&good[..good.len() - 1]).is_err());
        let mut f = good.clone();
        f.push(0);
        assert!(check(&f).is_err());
        let mut f = good.clone();
        f[12..16].copy_from_slice(&153_600u32.to_le_bytes());
        assert_eq!(check(&f), Err(Refused::Length(good.len())));
        let mut h = handshake();
        h[500] = 1;
        assert_eq!(check(&h), Err(Refused::Header));
        let j = Picture {
            width: 320,
            height: 320,
            format: Format::Jpeg,
            bytes: jpeg(500),
        };
        assert_eq!(frame(&p, &j), Err(Refused::Misfit));
        let small = hello(&reply(0x36)).panel().unwrap();
        assert_eq!(frame(&small, &picture(&p)), Err(Refused::Misfit));
        for other in [Wire::Ly, Wire::Ly1, Wire::Hid, Wire::Bulk] {
            assert!(check_any(other, &good).is_err(), "{other:?}");
            assert!(check_any(other, &handshake()).is_err(), "{other:?}");
        }
    }

    #[test]
    fn a_session() {
        let mut fake = Fake::default();
        fake.answers.push_back(reply(0x66));
        fake.answers.push_back(vec![0; ACK]);
        let mut s = Session::start(fake, Wire::Ali).unwrap();
        let pic = picture(&s.panel());
        assert!(s.show(&pic).unwrap());
        // No answer to a picture: counted, as for the bar.
        assert!(!s.show(&pic).unwrap());
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake());
        assert_eq!(sent[1].len(), 16 + 204_800);
        let mut fake = Fake::default();
        fake.answers.push_back(reply(0x10));
        assert!(matches!(
            Session::start(fake, Wire::Ali),
            Err(Trouble::Unanswered)
        ));
    }
}
