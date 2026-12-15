//! 0416:5302, the `DA DB DC DD` protocol: Thermalright's Trofeo Vision 6.86" and the small
//! square screens of its coolers (Frozen Warframe SE, BA120 Vision, Assassin Spirit 120
//! Vision …). TRCC speaks it in `ThreadSendDeviceDataH` (`USBLCDNEW.dll`, read by
//! thermalright-trcc-linux: `doc/PROTOCOL_USBLCDNEW.md`, `hid_lcd.py` "type 2"), and InfoPanel
//! (`HidPanelDevice.cs`) through Windows' HID driver, as this does: every 512 bytes are one
//! output report of id 0. (TRCC and InfoPanel send the pictures over the screen's bulk
//! interface instead where that has WinUSB as its driver; this never asks for that.)
//!
//! - handshake: 512 bytes, the magic, byte 12 = 1; the answer echoes the magic and byte 12,
//!   and names the model in byte 5 ("PM") and how it is built in in byte 4 ("SUB");
//! - a picture: a 20-byte header (the magic, 2 in byte 4, 1 in byte 6 for RGB565, width and
//!   height as two-byte numbers at 8 and 10, 2 in byte 12, the length at 16) and the picture,
//!   padded with zeros to a multiple of 512, sent 512 bytes at a time; nothing is read back.
//!
//! Only the handshake and pictures pass [`check`]: byte 12 is 1 or 2 and byte 4 of a picture
//! 2 (TRCC's `SSCRM_CMD_TYPE_DEV_INFO` and `_PICTURE`; 3 logo, 4 firmware, 5 to 9 the rest
//! are refused). The packets after a picture's first carry its bytes, whatever they are, so a
//! picture is checked whole, and sent whole or not at all.
//!
//! The models are those both sources agree on (InfoPanel's `GetModelByPM`, TRCC's
//! `pm_to_fbl` and `get_profile`): left out are PM 49, 50, 53, 100 and 101 (one says RGB565
//! 320 x 240 or big-endian, the other JPEG 320 x 320 or little-endian), 32 (the two write
//! different sizes into the header), and those only one of them names. RGB565 headers say
//! 240 x 320 whatever the screen, as TRCC does (`struct.pack('<HH', 240, 320)  # C#
//! hardcoded`); InfoPanel writes the size, the same for its 240 x 320 screens; the 240 x 240
//! one (PM 36) is TRCC's, which two of its owners saw work.

use std::time::Duration;

use super::{Format, Hello, Link, PACKET, Panel, Picture, Refused, Wire, byte, u32_at};
use crate::hidio::Channel;

pub const MAGIC: [u8; 4] = [0xDA, 0xDB, 0xDC, 0xDD];
/// A picture's header.
pub const HEADER: usize = 20;
/// InfoPanel never sends a JPEG of more than 400,000 bytes to these: larger ones left a
/// 6.86" black until it was plugged in again (its issue 139).
pub const MOST: usize = 400_000;
/// What an RGB565 header says, whatever the screen (TRCC).
const RGB565_SIZE: (u32, u32) = (240, 320);

/// The handshake.
pub fn handshake() -> Vec<u8> {
    let mut b = vec![0u8; PACKET];
    b[..4].copy_from_slice(&MAGIC);
    b[12] = 1;
    b
}

fn u16_at(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

/// Whether `b` is the handshake or a whole picture; `true`: the handshake.
pub fn check(b: &[u8]) -> Result<bool, Refused> {
    if b.len() < PACKET || !b.len().is_multiple_of(PACKET) {
        return Err(Refused::Length(b.len()));
    }
    if b[..4] != MAGIC {
        return Err(Refused::Kind(b[0], b[1]));
    }
    match b[12] {
        1 => {
            let rest = b[4..12].iter().chain(&b[13..]);
            if b.len() != PACKET || !rest.clone().all(|&x| x == 0) {
                return Err(Refused::Header);
            }
            Ok(true)
        }
        2 => check_picture(b).map(|()| false),
        c => Err(Refused::Command(c)),
    }
}

fn check_picture(b: &[u8]) -> Result<(), Refused> {
    if b[4] != 2 {
        return Err(Refused::Command(b[4]));
    }
    if b[5] != 0 || b[7] != 0 || b[13..16].iter().any(|&x| x != 0) {
        return Err(Refused::Header);
    }
    let (w, h, len) = (u16_at(b, 8), u16_at(b, 10), u32_at(b, 16) as usize);
    let sane = match b[6] {
        0 => {
            (1..=4096).contains(&w)
                && (1..=4096).contains(&h)
                && (2..=MOST).contains(&len)
                && b[HEADER..HEADER + 2] == [0xFF, 0xD8]
        }
        1 => (w, h) == RGB565_SIZE && [240 * 320 * 2, 240 * 240 * 2].contains(&len),
        _ => false,
    };
    if !sane {
        return Err(Refused::Header);
    }
    if b.len() != (HEADER + len).next_multiple_of(PACKET) {
        return Err(Refused::Length(b.len()));
    }
    if b[HEADER + len..].iter().any(|&x| x != 0) {
        return Err(Refused::Header);
    }
    Ok(())
}

/// What the answer says (pure): proper when it echoes the magic and byte 12 is 1 (TRCC's
/// test; InfoPanel only notes it).
pub fn hello(reply: &[u8]) -> Hello {
    Hello {
        wire: Wire::Hid,
        answered: true,
        proper: reply.len() >= HEADER && reply[..4] == MAGIC && byte(reply, 12) == 1,
        model: byte(reply, 5),
        sub: byte(reply, 4),
        ..Hello::default()
    }
}

/// The screens by their PM byte (and SUB, where that names them).
pub fn panel(h: &Hello) -> Option<Panel> {
    if !h.proper {
        return None;
    }
    let le = |name, w, h| Panel::rgb565(name, w, h, false);
    let p = match (h.model, h.sub) {
        (128, _) => Panel {
            most: MOST,
            ..Panel::jpeg("Thermalright Trofeo Vision 6.86\u{201d}", 1280, 480)
        },
        (65, _) => Panel {
            most: MOST,
            ..Panel::jpeg("Thermalright Elite Vision 9.16\u{201d}", 1920, 462)
        },
        (64, _) => Panel {
            most: MOST,
            ..Panel::jpeg("Thermalright screen 1600\u{d7}720", 1600, 720)
        },
        (10, _) => Panel {
            most: MOST,
            ..Panel::jpeg("Thermalright screen 960\u{d7}540", 960, 540)
        },
        (12, _) => Panel {
            most: MOST,
            ..Panel::jpeg("Thermalright screen 800\u{d7}480", 800, 480)
        },
        // TRCC takes RGB565 from the fan screen at SUB 4: left out.
        (54, s) if s != 4 => Panel {
            most: MOST,
            ..Panel::jpeg("Thermalright LC5 (360\u{d7}360)", 360, 360)
        },
        (58, 0) => le("Thermalright Frozen Warframe SE", 320, 240),
        (58, _) => le("Thermalright LM26", 320, 240),
        (51, _) => le("Thermalright Frozen Warframe", 320, 240),
        (52, _) => le("Thermalright BA120 Vision", 320, 240),
        (36, _) => le("Thermalright Assassin Spirit 120 Vision", 240, 240),
        _ => return None,
    };
    Some(p.turned_for(h.sub))
}

/// A picture as it is sent: the header, the picture, zeros to a multiple of 512.
pub fn frame(p: &Panel, pic: &Picture) -> Result<Vec<u8>, Refused> {
    if !p.fits(pic) {
        return Err(Refused::Misfit);
    }
    let (w, h, rgb) = match pic.format {
        Format::Jpeg => {
            let (w, h) = p.named((pic.width, pic.height));
            (w, h, 0)
        }
        Format::Rgb565 { .. } => (RGB565_SIZE.0, RGB565_SIZE.1, 1),
    };
    let len = pic.bytes.len();
    let mut b = vec![0u8; (HEADER + len).next_multiple_of(PACKET)];
    b[..4].copy_from_slice(&MAGIC);
    (b[4], b[6], b[12]) = (2, rgb, 2);
    b[8..10].copy_from_slice(&(w as u16).to_le_bytes());
    b[10..12].copy_from_slice(&(h as u16).to_le_bytes());
    b[16..20].copy_from_slice(&(len as u32).to_le_bytes());
    b[HEADER..HEADER + len].copy_from_slice(&pic.bytes);
    Ok(b)
}

/// The screen through Windows' HID driver: its collection of 512-byte reports (513 with the
/// id), opened shared ([`crate::hidio`]). Never opened in a check.
pub struct HidScreen {
    channel: Channel,
}

impl HidScreen {
    pub fn open(path: &str) -> crate::Result<Self> {
        if cfg!(test) {
            return Err(crate::hidio::refused(
                "USB screens are not opened in a check",
            ));
        }
        let channel = Channel::open(path)?;
        let (input, output, _) = channel.sizes();
        if output != PACKET + 1 || input < 2 {
            return Err(crate::hidio::refused(
                "it is not the screen of 512-byte reports this speaks to",
            ));
        }
        Ok(Self { channel })
    }
}

impl Link for HidScreen {
    /// One output report of id 0 for every 512 bytes; a pause of a millisecond after every
    /// 32, as InfoPanel paces the many reports of an RGB565 picture.
    fn put(&mut self, what: super::Checked<'_>) -> crate::Result<()> {
        if what.wire() != Wire::Hid {
            return Err(crate::hidio::refused("a packet of another protocol"));
        }
        let mut report = vec![0u8; PACKET + 1];
        for (i, c) in what.bytes().chunks(PACKET).enumerate() {
            report[1..].copy_from_slice(c);
            self.channel.write(&report)?;
            if i % 32 == 31 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }

    /// The next input report, without its id. Windows keeps those that came since the screen
    /// was opened, so the answer to the handshake is read after it was sent.
    fn get(&mut self, into: &mut [u8], ms: u32) -> crate::Result<usize> {
        let Some(r) = self.channel.read(Duration::from_millis(u64::from(ms)))? else {
            return Ok(0);
        };
        let data = r.get(1..).unwrap_or_default();
        let n = data.len().min(into.len());
        into[..n].copy_from_slice(&data[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fake, jpeg};
    use super::super::{Checked, Session, Trouble, check as check_any, handshake as hello_of};
    use super::*;

    /// The answer of a 6.86" (PM 128, SUB 1), as thermalright-trcc-linux's reporters saw it.
    fn reply(pm: u8, sub: u8) -> Vec<u8> {
        let mut r = vec![0u8; PACKET];
        r[..4].copy_from_slice(&MAGIC);
        (r[4], r[5], r[12], r[16]) = (sub, pm, 1, 0x10);
        r
    }

    fn picture(w: u32, h: u32, format: Format, n: usize) -> Picture {
        let bytes = match format {
            Format::Jpeg => jpeg(n),
            Format::Rgb565 { .. } => vec![0xAB; (w * h * 2) as usize],
        };
        Picture {
            width: w,
            height: h,
            format,
            bytes,
        }
    }

    #[test]
    fn the_handshake_and_the_answer() {
        let h = handshake();
        assert_eq!(
            &h[..13],
            &[0xDA, 0xDB, 0xDC, 0xDD, 0, 0, 0, 0, 0, 0, 0, 0, 1]
        );
        assert_eq!(h.len(), 512);
        assert_eq!(check(&h), Ok(true));
        assert_eq!(hello_of(Wire::Hid), h);
        let said = hello(&reply(128, 1));
        assert!(said.proper);
        let p = said.panel().unwrap();
        assert_eq!(
            (p.width, p.height, p.format, p.untested),
            (1280, 480, Format::Jpeg, true)
        );
        assert_eq!((said.turn(), p.wire(true)), (0, (1280, 480)));
        // SUB 2: sent standing, the header still says 1280 x 480 (TRCC and InfoPanel).
        let p = hello(&reply(128, 2)).panel().unwrap();
        assert_eq!(p.wire(true), (480, 1280));
        let f = frame(&p, &picture(480, 1280, Format::Jpeg, 9000)).unwrap();
        assert_eq!((u16_at(&f, 8), u16_at(&f, 10)), (1280, 480));
        // Answers that are not as they should be, and models left out.
        let mut odd = reply(128, 1);
        odd[12] = 0;
        assert_eq!(hello(&odd).panel(), None);
        assert_eq!(hello(&reply(128, 1)[..19]).panel(), None);
        for pm in [0, 1, 32, 49, 50, 53, 100, 101, 255] {
            assert_eq!(hello(&reply(pm, 0)).panel(), None, "PM {pm}");
        }
        assert_eq!(hello(&reply(54, 4)).panel(), None);
        // The small ones: RGB565, sent standing (240 x 320).
        let p = hello(&reply(58, 0)).panel().unwrap();
        assert_eq!(
            (p.wire(true), p.format),
            ((240, 320), Format::Rgb565 { big: false })
        );
        assert_ne!(hello(&reply(58, 1)).panel().unwrap().name, p.name);
        let p = hello(&reply(36, 0)).panel().unwrap();
        assert_eq!((p.wire(true), p.square()), ((240, 240), true));
    }

    #[test]
    fn pictures_as_they_are_sent() {
        let p = hello(&reply(128, 1)).panel().unwrap();
        let pic = picture(1280, 480, Format::Jpeg, 1000);
        let f = frame(&p, &pic).unwrap();
        // 20 + 1000 bytes: two reports.
        assert_eq!(f.len(), 2 * PACKET);
        assert_eq!(&f[..4], &MAGIC);
        assert_eq!((f[4], f[5], f[6], f[7], f[12]), (2, 0, 0, 0, 2));
        assert_eq!(
            (u16_at(&f, 8), u16_at(&f, 10), u32_at(&f, 16)),
            (1280, 480, 1000)
        );
        assert_eq!(&f[HEADER..HEADER + 1000], &pic.bytes[..]);
        assert!(f[HEADER + 1000..].iter().all(|&x| x == 0));
        assert_eq!(check(&f), Ok(false));
        // RGB565: byte 6 is 1, the header says 240 x 320.
        let small = hello(&reply(36, 0)).panel().unwrap();
        let f = frame(&small, &picture(240, 240, Format::Rgb565 { big: false }, 0)).unwrap();
        assert_eq!((f[6], u16_at(&f, 8), u16_at(&f, 10)), (1, 240, 320));
        assert_eq!(f.len(), (20 + 240 * 240 * 2usize).next_multiple_of(512));
        assert_eq!(check(&f), Ok(false));
        // Pictures not of the screen are not made.
        assert_eq!(
            frame(&p, &picture(320, 240, Format::Jpeg, 100)),
            Err(Refused::Misfit)
        );
        assert_eq!(
            frame(&p, &picture(1280, 480, Format::Jpeg, MOST + 1)),
            Err(Refused::Misfit)
        );
    }

    #[test]
    fn nothing_else_passes() {
        let p = hello(&reply(128, 1)).panel().unwrap();
        let good = frame(&p, &picture(1280, 480, Format::Jpeg, 3000)).unwrap();
        // Every command but the two, in the handshake and in a picture.
        for c in 0..=255u8 {
            let mut h = handshake();
            h[12] = c;
            assert_eq!(check(&h).is_ok(), c == 1, "handshake {c}");
            let mut f = good.clone();
            f[12] = c;
            assert_eq!(check(&f).is_ok(), c == 2, "picture type {c}");
            let mut f = good.clone();
            f[4] = c;
            assert_eq!(check(&f).is_ok(), c == 2, "picture command {c}");
            let mut f = good.clone();
            f[6] = c;
            assert_eq!(check(&f).is_ok(), c == 0, "format {c}");
            for at in [5, 7, 13, 14, 15] {
                let mut f = good.clone();
                f[at] = c;
                assert_eq!(check(&f).is_ok(), c == 0, "byte {at} = {c}");
            }
            let mut h = handshake();
            h[4] = c;
            assert_eq!(check(&h).is_ok(), c == 0, "handshake byte 4 = {c}");
        }
        // Another magic, other lengths, a length the buffer does not have, bytes after it,
        // a JPEG that is none, an RGB565 header of another size.
        let mut f = good.clone();
        f[3] = 0xDE;
        assert!(check(&f).is_err());
        assert!(check(&good[..PACKET]).is_err());
        assert!(check(&good[..PACKET + 1]).is_err());
        let mut f = good.clone();
        f.extend([0; PACKET]);
        assert_eq!(check(&f), Err(Refused::Length(f.len())));
        let mut f = good.clone();
        f[16] = 0xFF;
        assert!(check(&f).is_err());
        let mut f = good.clone();
        *f.last_mut().unwrap() = 1;
        assert_eq!(check(&f), Err(Refused::Header));
        let mut f = good.clone();
        f[HEADER] = 0;
        assert_eq!(check(&f), Err(Refused::Header));
        let small = hello(&reply(58, 0)).panel().unwrap();
        let f = frame(&small, &picture(240, 320, Format::Rgb565 { big: false }, 0)).unwrap();
        assert_eq!(check(&f), Ok(false));
        let mut g = f.clone();
        g[8] = 64; // another width
        assert_eq!(check(&g), Err(Refused::Header));
        let mut h = handshake();
        h.extend([0; PACKET]);
        assert_eq!(check(&h), Err(Refused::Header));
        // A picture of this protocol is none of the others'.
        for other in [Wire::Ly, Wire::Ly1, Wire::Ali, Wire::Bulk] {
            assert!(check_any(other, &good).is_err(), "{other:?}");
            assert!(check_any(other, &handshake()).is_err(), "{other:?}");
        }
        assert!(Checked::new(Wire::Hid, &good).is_ok());
    }

    #[test]
    fn a_session() {
        let mut fake = Fake::default();
        fake.answers.push_back(reply(58, 0));
        let mut s = Session::start(fake, Wire::Hid).unwrap();
        assert_eq!(s.panel().name, "Thermalright Frozen Warframe SE");
        let pic = picture(240, 320, Format::Rgb565 { big: false }, 0);
        assert!(s.show(&pic).unwrap());
        assert!(
            s.show(&pic).unwrap(),
            "nothing is read back, nothing missed"
        );
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake());
        assert_eq!(sent[1].len(), (20 + 153_600usize).next_multiple_of(512));
        // An answer that isn't one, none, a model left out.
        let mut fake = Fake::default();
        fake.answers.push_back(vec![1, 2, 3]);
        assert!(matches!(
            Session::start(fake, Wire::Hid),
            Err(Trouble::Unanswered)
        ));
        assert!(matches!(
            Session::start(Fake::default(), Wire::Hid),
            Err(Trouble::Unanswered)
        ));
        let mut fake = Fake::default();
        fake.answers.push_back(reply(100, 0));
        assert!(matches!(
            Session::start(fake, Wire::Hid),
            Err(Trouble::Unknown(_))
        ));
    }

    #[test]
    fn nothing_is_opened_in_a_test() {
        assert!(HidScreen::open(r"\\?\HID#VID_0416&PID_5302#1#{x}").is_err());
    }
}
