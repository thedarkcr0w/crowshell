//! 87AD:70DB, ChiZhu's "USBDISPLAY": the `12 34 56 78` protocol over WinUSB (bulk out 0x01,
//! in 0x81) of most of Thermalright's pump-head and case screens (Grand, Hyper, Peerless,
//! Mjolnir, Stream, Wonder Vision …). TRCC speaks it in `ThreadSendDeviceData`
//! (`USBLCDNEW.dll`, read by thermalright-trcc-linux: `doc/PROTOCOL_USBLCDNEW.md`,
//! `bulk_lcd.py`), InfoPanel in `DoWinUsbChiZhuProtocol`:
//!
//! - handshake: 64 bytes, the magic and 1 at 56 (`SSCRM_CMD_TYPE_DEV_INFO`); the answer
//!   (1024 bytes) names its firmware in bytes 4 to 19 ("SSCRM-V1" …), or says `A1 A2 A3 A4`
//!   there while it is still starting; its model ("PM") is byte 24;
//! - a picture: a 64-byte header (the magic, 2 for a JPEG or 3 for RGB565 at 4, width and
//!   height at 8 and 12, 2 at 56 (`SSCRM_CMD_TYPE_PICTURE`), the length at 60) and the
//!   picture, in one write, which ends with a packet of no bytes when it fills its last one
//!   (WinUSB's `SHORT_PACKET_TERMINATE`, set for these pictures only); nothing is read back,
//!   and USBLCDNEW waits 15 ms after each.
//!
//! Only the handshake and pictures pass [`check`]: byte 56 is 1 or 2 (3 logo, 4 firmware, 5
//! to 9 the rest are refused, and any other number), byte 4 of a picture 2 or 3.
//!
//! The sources disagree on which byte is the SUB that says how a screen is built in:
//! USBLCDNEW and TRCC read byte 36, InfoPanel byte 28. Byte 36 turns the pictures (TRCC's
//! table); where InfoPanel's byte would make it another screen (PM 1 with 48 or 49, firmware
//! "SSCRM-V3" or "SPISCRM-V2"), only a screen both say the same of is drawn for. The models
//! are those both name the same size and kind; PM 128 (InfoPanel 1280 x 480, TRCC 480 x 480),
//! 50, 100 and 18 (one of them only) are left out.

use super::{Format, Hello, MOST_JPEG, Panel, Picture, Refused, Wire, byte, u32_at, word};

pub const MAGIC: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
pub const HEADER: usize = 64;
/// What a screen that is still starting says in bytes 4 to 7 (InfoPanel).
const BOOTING: [u8; 4] = [0xA1, 0xA2, 0xA3, 0xA4];
/// The commands at 56: the handshake's and a picture's.
const DEV_INFO: u32 = 1;
const PICTURE: u32 = 2;

/// The handshake.
pub fn handshake() -> Vec<u8> {
    let mut b = vec![0u8; HEADER];
    b[..4].copy_from_slice(&MAGIC);
    b[56] = DEV_INFO as u8;
    b
}

/// Whether `b` is the handshake or a whole picture; `true`: the handshake.
pub fn check(b: &[u8]) -> Result<bool, Refused> {
    if b.len() < HEADER {
        return Err(Refused::Length(b.len()));
    }
    if b[..4] != MAGIC {
        return Err(Refused::Kind(b[0], b[1]));
    }
    match u32_at(b, 56) {
        DEV_INFO => {
            let rest = b[4..56].iter().chain(&b[57..]);
            if b.len() != HEADER || rest.clone().any(|&x| x != 0) {
                return Err(Refused::Header);
            }
            Ok(true)
        }
        PICTURE => check_picture(b).map(|()| false),
        _ if b[57..60].iter().any(|&x| x != 0) => Err(Refused::Header),
        _ => Err(Refused::Command(b[56])),
    }
}

fn check_picture(b: &[u8]) -> Result<(), Refused> {
    let cmd = u32_at(b, 4);
    if !(2..=3).contains(&cmd) {
        return Err(if b[5..8].iter().any(|&x| x != 0) {
            Refused::Header
        } else {
            Refused::Command(b[4])
        });
    }
    let (w, h, len) = (u32_at(b, 8), u32_at(b, 12), u32_at(b, 60) as usize);
    let sane = (1..=4096).contains(&w)
        && (1..=4096).contains(&h)
        && b[16..56].iter().all(|&x| x == 0)
        && match cmd {
            2 => (2..=MOST_JPEG).contains(&len) && b.get(HEADER..HEADER + 2) == Some(&[0xFF, 0xD8]),
            _ => len == (w * h * 2) as usize,
        };
    if !sane {
        return Err(Refused::Header);
    }
    if b.len() != HEADER + len {
        return Err(Refused::Length(b.len()));
    }
    Ok(())
}

/// What the answer says (pure): proper when byte 24 is not zero (TRCC's test, on an answer
/// of at least 41 bytes).
pub fn hello(reply: &[u8]) -> Hello {
    let mut ident = [0u8; 16];
    if let Some(b) = reply.get(4..20) {
        ident.copy_from_slice(b);
    }
    Hello {
        wire: Wire::Bulk,
        answered: true,
        proper: reply.len() >= 41 && reply[24] != 0,
        booting: reply.get(4..8) == Some(&BOOTING),
        model: byte(reply, 24),
        sub: byte(reply, 36),
        sub28: byte(reply, 28),
        id: word(reply, 21),
        ident,
        ..Hello::default()
    }
}

/// Whether its firmware calls itself so.
fn firmware(h: &Hello, name: &str) -> bool {
    let n = h.ident.iter().position(|&c| c == 0).unwrap_or(16);
    &h.ident[..n] == name.as_bytes()
}

/// The screens by their PM byte.
pub fn panel(h: &Hello) -> Option<Panel> {
    if !h.proper || h.booting {
        return None;
    }
    let j = Panel::jpeg;
    let p = match h.model {
        1 => match (h.sub, h.sub28) {
            (48, 48) => j("Thermalright screen 1600\u{d7}720", 1600, 720),
            (49, 49) => j("Thermalright screen 1920\u{d7}462", 1920, 462),
            (a, b) if [48, 49].contains(&a) || [48, 49].contains(&b) => return None,
            _ => j("Thermalright screen 480\u{d7}480", 480, 480),
        },
        3 => j("Thermalright Core Vision", 480, 480),
        4 => j("Thermalright screen 480\u{d7}480", 480, 480),
        5 => j("Thermalright Mjolnir Vision", 320, 240),
        6 => j("Thermalright Frozen Warframe Ultra", 480, 480),
        7 | 14 => j("Thermalright screen 640\u{d7}480", 640, 480),
        9 | 11 => j("Thermalright screen 854\u{d7}480", 854, 480),
        10 | 16 => j("Thermalright screen 960\u{d7}540", 960, 540),
        12 => j("Thermalright screen 800\u{d7}480", 800, 480),
        13 | 17 => j("Thermalright screen 960\u{d7}320", 960, 320),
        15 => j("Thermalright screen 640\u{d7}172", 640, 172),
        32 => Panel::rgb565("Thermalright screen 320\u{d7}320", 320, 320, true),
        63 | 64 => j("Thermalright screen 1600\u{d7}720", 1600, 720),
        65 | 66 => j("Thermalright screen 1920\u{d7}462", 1920, 462),
        68 => j("Thermalright screen 1280\u{d7}480", 1280, 480),
        69 => j("Thermalright screen 1920\u{d7}440", 1920, 440),
        129 => j("Thermalright Grand Vision", 480, 480),
        _ => return None,
    };
    // InfoPanel names these by their firmware, whatever the PM: only where both agree.
    if firmware(h, "SSCRM-V3") && (p.width, p.height) != (1600, 720) {
        return None;
    }
    if firmware(h, "SPISCRM-V2") && h.model != 32 {
        return None;
    }
    let mut p = p.turned_for(h.sub);
    // The Frozen Warframe Ultra (PM 6) is built in upside down (thermalright-trcc-linux, its
    // issue 137, seen by its owner).
    if h.model == 6 {
        p.base = (p.base + 180) % 360;
    }
    Some(p)
}

/// A picture as it is sent: the header and the picture.
pub fn frame(p: &Panel, pic: &Picture) -> Result<Vec<u8>, Refused> {
    if !p.fits(pic) {
        return Err(Refused::Misfit);
    }
    let cmd: u32 = match pic.format {
        Format::Jpeg => 2,
        Format::Rgb565 { .. } => 3,
    };
    let (w, h) = p.named((pic.width, pic.height));
    let mut b = vec![0u8; HEADER];
    b[..4].copy_from_slice(&MAGIC);
    b[4..8].copy_from_slice(&cmd.to_le_bytes());
    b[8..12].copy_from_slice(&w.to_le_bytes());
    b[12..16].copy_from_slice(&h.to_le_bytes());
    b[56..60].copy_from_slice(&PICTURE.to_le_bytes());
    b[60..64].copy_from_slice(&(pic.bytes.len() as u32).to_le_bytes());
    b.extend_from_slice(&pic.bytes);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fake, jpeg};
    use super::super::{Session, Trouble, check as check_any};
    use super::*;

    fn reply(pm: u8, sub: u8) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[..4].copy_from_slice(&MAGIC);
        r[4..12].copy_from_slice(b"SSCRM-V1");
        (r[24], r[28], r[36]) = (pm, sub, sub);
        r
    }

    fn picture(p: &Panel, n: usize) -> Picture {
        let (width, height) = p.wire(true);
        let bytes = match p.format {
            Format::Jpeg => jpeg(n),
            Format::Rgb565 { .. } => vec![0x33; (width * height * 2) as usize],
        };
        Picture {
            width,
            height,
            format: p.format,
            bytes,
        }
    }

    #[test]
    fn the_handshake_and_the_screens() {
        let h = handshake();
        assert_eq!((h.len(), &h[..4], h[56]), (64, &MAGIC[..], 1));
        assert_eq!(check(&h), Ok(true));
        let p = hello(&reply(129, 0)).panel().unwrap();
        assert_eq!(
            (p.wire(true), p.format, p.untested),
            ((480, 480), Format::Jpeg, true)
        );
        let p = hello(&reply(32, 0)).panel().unwrap();
        assert_eq!(p.format, Format::Rgb565 { big: true });
        // Turned by TRCC's table and byte 36.
        assert_eq!(hello(&reply(64, 1)).turn(), 180);
        assert_eq!(hello(&reply(64, 3)).turn(), 0);
        assert_eq!(hello(&reply(6, 1)).turn(), 180);
        assert_eq!(hello(&reply(9, 1)).turn(), 0);
        // Built in standing (SUB 5 and more on 854 x 480): a quarter, counted up.
        assert_eq!(hello(&reply(9, 5)).turn(), 90);
        // Starting, not answering as it should, models left out.
        let mut r = reply(3, 0);
        r[4..8].copy_from_slice(&BOOTING);
        assert!(hello(&r).booting && hello(&r).panel().is_none());
        assert_eq!(hello(&reply(0, 0)).panel(), None);
        assert_eq!(hello(&reply(3, 0)[..40]).panel(), None);
        for pm in [2, 8, 18, 50, 100, 128, 255] {
            assert_eq!(hello(&reply(pm, 0)).panel(), None, "PM {pm}");
        }
        // PM 1: by the SUB both bytes say; where only one says 48 or 49, none.
        assert_eq!(hello(&reply(1, 48)).panel().unwrap().width, 1600);
        assert_eq!(hello(&reply(1, 0)).panel().unwrap().width, 480);
        let mut r = reply(1, 0);
        r[28] = 49;
        assert_eq!(hello(&r).panel(), None);
        // InfoPanel's firmware names.
        let mut r = reply(7, 0x20);
        r[4..12].copy_from_slice(b"SSCRM-V3");
        assert_eq!(hello(&r).panel(), None);
        let mut r = reply(64, 1);
        r[4..12].copy_from_slice(b"SSCRM-V3");
        assert_eq!(hello(&r).panel().unwrap().width, 1600);
        let mut r = reply(3, 0x20);
        r[4..14].copy_from_slice(b"SPISCRM-V2");
        assert_eq!(hello(&r).panel(), None);
    }

    #[test]
    fn pictures_and_nothing_else() {
        let p = hello(&reply(129, 0)).panel().unwrap();
        let good = frame(&p, &picture(&p, 5000)).unwrap();
        assert_eq!(good.len(), 64 + 5000);
        assert_eq!(
            (u32_at(&good, 4), u32_at(&good, 8), u32_at(&good, 12)),
            (2, 480, 480)
        );
        assert_eq!((u32_at(&good, 56), u32_at(&good, 60)), (2, 5000));
        assert_eq!(check(&good), Ok(false));
        let rgb = hello(&reply(32, 0)).panel().unwrap();
        let good565 = frame(&rgb, &picture(&rgb, 0)).unwrap();
        assert_eq!((u32_at(&good565, 4), good565.len()), (3, 64 + 204_800));
        assert_eq!(check(&good565), Ok(false));
        for c in 0..=255u8 {
            let mut f = good.clone();
            f[56] = c;
            assert_eq!(check(&f).is_ok(), c == 2, "type {c}");
            let mut h = handshake();
            h[56] = c;
            assert_eq!(check(&h).is_ok(), c == 1, "handshake type {c}");
            let mut f = good.clone();
            f[4] = c;
            assert_eq!(check(&f).is_ok(), c == 2, "JPEG command {c}");
            let mut f = good565.clone();
            f[4] = c;
            assert_eq!(check(&f).is_ok(), c == 3, "RGB565 command {c}");
            for at in [5, 7, 16, 30, 55, 57, 59] {
                let mut f = good.clone();
                f[at] = c;
                assert_eq!(check(&f).is_ok(), c == 0, "byte {at} = {c}");
                let mut h = handshake();
                h[at] = c;
                assert_eq!(check(&h).is_ok(), c == 0, "handshake byte {at} = {c}");
            }
        }
        // A large command at 56, lengths that are not the picture's, a JPEG that is none.
        let mut f = good.clone();
        f[58] = 1;
        assert_eq!(check(&f), Err(Refused::Header));
        assert!(check(&good[..good.len() - 1]).is_err());
        let mut f = good.clone();
        f.push(0);
        assert!(check(&f).is_err());
        let mut f = good.clone();
        f[HEADER + 1] = 0;
        assert_eq!(check(&f), Err(Refused::Header));
        let mut f = good565.clone();
        f[8] = 0x41; // 321 wide
        assert_eq!(check(&f), Err(Refused::Header));
        let mut h = handshake();
        h.push(0);
        assert_eq!(check(&h), Err(Refused::Header));
        assert_eq!(
            frame(&p, &picture(&rgb, 0)),
            Err(Refused::Misfit),
            "a picture of another screen"
        );
        for other in [Wire::Ly, Wire::Ly1, Wire::Hid, Wire::Ali] {
            assert!(check_any(other, &good).is_err(), "{other:?}");
            assert!(check_any(other, &handshake()).is_err(), "{other:?}");
        }
    }

    #[test]
    fn a_session() {
        let mut fake = Fake::default();
        fake.answers.push_back(reply(65, 1));
        let mut s = Session::start(fake, Wire::Bulk).unwrap();
        assert_eq!(s.panel().wire(true), (1920, 462));
        let pic = picture(&s.panel(), 3000);
        assert!(s.show(&pic).unwrap() && s.show(&pic).unwrap());
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake());
        assert_eq!(sent[1].len(), 64 + 3000);
        // Still starting: asked again later.
        let mut r = reply(3, 0);
        r[4..8].copy_from_slice(&BOOTING);
        let mut fake = Fake::default();
        fake.answers.push_back(r);
        assert!(matches!(
            Session::start(fake, Wire::Bulk),
            Err(Trouble::Booting)
        ));
        let mut fake = Fake::default();
        fake.answers.push_back(reply(128, 0));
        assert!(matches!(
            Session::start(fake, Wire::Bulk),
            Err(Trouble::Unknown(_))
        ));
    }
}
