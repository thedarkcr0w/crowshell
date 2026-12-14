//! USB screens that are no display of Windows': Thermalright's Trofeo Vision bar (USB
//! 0416:5408, "USBDISPLAY", on WinUSB) is sent whole JPEG pictures in chunks over a bulk pipe.
//! This is what goes over the wire, as pure functions, and a [`Session`] that speaks it over
//! any [`Link`]; [`crate::winusb`] is the link to the real device.
//!
//! Only two kinds of packet can ever be sent, by construction: the handshake (`02 FF`, byte 8
//! `01`, the rest zero) and picture chunks (`01 FF`, byte 8 `01`). A [`Link`] takes nothing
//! but a [`Checked`] buffer, and only [`Checked::new`] makes one, after it looked at every byte
//! that tells the firmware what to do. Byte 8 = 3 in a chunk is the firmware's update, which
//! writes its flash (a wrong one leaves the screen dead until it is programmed with a clip):
//! refused, as is every other value but 1. Nothing here sends control transfers, resets or
//! aborts pipes.
//!
//! The protocol is TRCC 2.1.6's (`USBLCDNEW.dll`, `ThreadSendDeviceDataLY`), as
//! thermalright-trcc-linux (`ly_lcd.py`) and turing-smart-screen (`TrofeoVisionLy`) read it:
//!
//! - handshake: 2048 bytes out, 512 back (`03 FF`, byte 8 `01`); byte 20 is the model,
//!   byte 22 + 1 the "SUB" that says which way up the panel is built in;
//! - a picture: one baseline JPEG of the whole panel, in 512-byte chunks of a 16-byte header
//!   and 496 bytes of it, padded with empty chunks to a multiple of four, written 4096 bytes
//!   at a time; then 512 bytes back, `03 FF … 01` when it was taken;
//! - the panel shows its own logo two or three seconds after the last picture: it is sent
//!   again before that.

use core::fmt;

/// Thermalright's (Winbond's) vendor id, and the Trofeo Vision's "LY" product.
pub const VENDOR: u16 = 0x0416;
pub const PRODUCT_LY: u16 = 0x5408;

/// A packet of the bulk pipes (high speed).
pub const PACKET: usize = 512;
/// A chunk's header, and the bytes of the picture after it.
pub const HEADER: usize = 16;
pub const DATA: usize = PACKET - HEADER;
/// The handshake that is sent.
pub const HANDSHAKE_LEN: usize = 2048;
/// The most that is written at a time.
pub const WRITE: usize = 4096;
/// Chunks are sent in fours.
const CHUNKS_ALIGN: usize = 4;
/// TRCC never sends a JPEG of 450,000 bytes or more; at 570 KB the panel was seen to drop it.
pub const MOST_JPEG: usize = 450_000;
/// How long the answer to the handshake, and to a picture, may take.
pub const HELLO_MS: u32 = 1000;
pub const ACK_MS: u32 = 500;
/// Pictures without an answer in a row, after which the handshake is made again (TRCC: one).
pub const MISSES: u32 = 5;

/// Why a buffer may not be sent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    /// Its length is none of those that are sent.
    Length(usize),
    /// Its first two bytes are neither the handshake's nor a chunk's.
    Kind(u8, u8),
    /// Byte 8, the command, is not 1 (3 is the firmware's update).
    Command(u8),
    /// A byte of the header that must be zero is not, or a count is impossible.
    Header,
    /// An empty chunk before a chunk of the picture.
    Order,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Length(n) => write!(f, "refused: {n} bytes is no packet of a picture"),
            Refused::Kind(a, b) => write!(f, "refused: a packet that begins {a:02x} {b:02x}"),
            Refused::Command(c) => write!(f, "refused: command {c} (only 1 is ever sent)"),
            Refused::Header => f.write_str("refused: a header that is not as it must be"),
            Refused::Order => f.write_str("refused: an empty chunk before the picture's"),
        }
    }
}

/// A buffer that may be sent: the handshake, or chunks of a picture. The only thing a
/// [`Link`] takes.
#[derive(Clone, Copy, Debug)]
pub struct Checked<'a>(&'a [u8]);

impl<'a> Checked<'a> {
    pub fn new(b: &'a [u8]) -> Result<Self, Refused> {
        check(b).map(|()| Self(b))
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.0
    }
}

/// Whether `b` is the handshake, or up to [`WRITE`] bytes of a picture's chunks.
pub fn check(b: &[u8]) -> Result<(), Refused> {
    if b.len() < HEADER {
        return Err(Refused::Length(b.len()));
    }
    if b[8] != 1 {
        return Err(Refused::Command(b[8]));
    }
    match (b[0], b[1]) {
        (0x02, 0xFF) => {
            if b.len() != HANDSHAKE_LEN {
                return Err(Refused::Length(b.len()));
            }
            let rest = b[2..8].iter().chain(&b[9..]);
            rest.clone().all(|&x| x == 0).then_some(()).ok_or(Refused::Header)
        }
        (0x01, 0xFF) => check_chunks(b),
        (x, y) => Err(Refused::Kind(x, y)),
    }
}

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

fn check_chunks(b: &[u8]) -> Result<(), Refused> {
    if b.len() % PACKET != 0 || b.len() > WRITE {
        return Err(Refused::Length(b.len()));
    }
    let mut padding = false;
    for c in b.chunks(PACKET) {
        if c.iter().all(|&x| x == 0) {
            padding = true;
            continue;
        }
        if padding {
            return Err(Refused::Order);
        }
        if (c[0], c[1]) != (0x01, 0xFF) {
            return Err(Refused::Kind(c[0], c[1]));
        }
        if c[8] != 1 {
            return Err(Refused::Command(c[8]));
        }
        let total = u32::from_le_bytes([c[2], c[3], c[4], c[5]]) as usize;
        let (len, count, index) = (u16_at(c, 6), u16_at(c, 9), u16_at(c, 11));
        let sane = (1..=MOST_JPEG + 1).contains(&total)
            && (1..=DATA).contains(&len)
            && index < count
            && count == total.div_ceil(DATA)
            && c[13..HEADER].iter().all(|&x| x == 0)
            && c[HEADER + len..].iter().all(|&x| x == 0);
        if !sane {
            return Err(Refused::Header);
        }
    }
    // The first is never padding (`b[8]` was 1).
    Ok(())
}

/// The handshake.
pub fn handshake() -> Vec<u8> {
    let mut b = vec![0u8; HANDSHAKE_LEN];
    (b[0], b[1], b[8]) = (0x02, 0xFF, 0x01);
    b
}

/// What a panel says of itself in its answer to the handshake.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hello {
    /// Bytes 16 to 19.
    pub id: u32,
    /// Byte 20: 3 or less is the 9.16" bar, 4 the 6.86", 5 the 11.3".
    pub model: u8,
    /// Byte 22 + 1, as TRCC counts it: how the panel is built in.
    pub sub: u8,
    /// What bytes 24 to 31 and 44 say of its size, for the record (TRCC never reads them).
    pub said: (u32, u32),
}

/// What a panel is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Panel {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
}

impl Panel {
    /// The Trofeo Vision 9.16" bar: what a panel is taken for before it said otherwise.
    pub const BAR: Panel = Panel {
        name: "Thermalright 9.16\u{201d} bar",
        width: 1920,
        height: 462,
    };

    /// By the model byte of the handshake's answer.
    pub fn of_model(model: u8) -> Option<Panel> {
        Some(match model {
            0..=3 => Self::BAR,
            4 => Panel {
                name: "Thermalright 6.86\u{201d} screen",
                width: 1280,
                height: 480,
            },
            5 => Panel {
                name: "Thermalright 11.3\u{201d} bar",
                width: 1920,
                height: 440,
            },
            _ => return None,
        })
    }
}

impl Hello {
    pub fn panel(&self) -> Option<Panel> {
        Panel::of_model(self.model)
    }

    /// Whether pictures are turned around before they are sent, to stand upright: so unless
    /// SUB is 2, 3 or 4 (TRCC's table for the wide panels; turing-smart-screen says 2 and 4,
    /// which is why the user can turn it again).
    pub fn turned(&self) -> bool {
        !matches!(self.sub, 2..=4)
    }
}

/// The answer to the handshake, if it is one.
pub fn hello(reply: &[u8]) -> Option<Hello> {
    if reply.len() < 23 || (reply[0], reply[1], reply[8]) != (0x03, 0xFF, 0x01) {
        return None;
    }
    let word = |at: usize| {
        let b = reply.get(at..at + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let said = match (word(24), word(28), reply.get(44)) {
        (Some(w), Some(h), Some(cut)) => (w, h.saturating_sub(u32::from(*cut))),
        _ => (0, 0),
    };
    Some(Hello {
        id: word(16)?,
        model: reply[20],
        sub: reply[22].wrapping_add(1),
        said,
    })
}

/// Whether the answer to a picture says it was taken.
pub fn is_ack(reply: &[u8]) -> bool {
    reply.len() > 8 && (reply[0], reply[1], reply[8]) == (0x03, 0xFF, 0x01)
}

/// A JPEG in chunks as they are sent, padded with empty ones to a multiple of four. A JPEG
/// whose length is a whole number of chunks gets one more byte after its end (the sources
/// differ on how such a one is counted). Empty and too large ones are refused.
pub fn chunks(jpeg: &[u8]) -> Result<Vec<u8>, Refused> {
    if jpeg.is_empty() || jpeg.len() > MOST_JPEG {
        return Err(Refused::Length(jpeg.len()));
    }
    let total = jpeg.len() + usize::from(jpeg.len() % DATA == 0);
    let n = total.div_ceil(DATA);
    let mut buf = vec![0u8; n.next_multiple_of(CHUNKS_ALIGN) * PACKET];
    for (i, c) in buf.chunks_mut(PACKET).take(n).enumerate() {
        let from = i * DATA;
        let len = (total - from).min(DATA);
        (c[0], c[1], c[8]) = (0x01, 0xFF, 0x01);
        c[2..6].copy_from_slice(&(total as u32).to_le_bytes());
        c[6..8].copy_from_slice(&(len as u16).to_le_bytes());
        c[9..11].copy_from_slice(&(n as u16).to_le_bytes());
        c[11..13].copy_from_slice(&(i as u16).to_le_bytes());
        let have = jpeg.len().saturating_sub(from).min(len);
        c[HEADER..HEADER + have].copy_from_slice(&jpeg[from..from + have]);
    }
    Ok(buf)
}

/// The writes of a buffer of chunks: 4096 bytes, the last one 2048 when that is what is left.
pub fn writes(buf: &[u8]) -> impl Iterator<Item = &[u8]> {
    buf.chunks(WRITE)
}

/// What carries bytes to a screen and back. Nothing but checked buffers goes out.
pub trait Link {
    /// Sends all of it, or fails.
    fn put(&mut self, what: Checked<'_>) -> crate::Result<()>;
    /// Reads one packet, waiting at most `ms`; how many bytes came (0: none in time).
    fn get(&mut self, into: &mut [u8], ms: u32) -> crate::Result<usize>;
}

/// What went wrong.
#[derive(Debug)]
pub enum Trouble {
    Refused(Refused),
    /// The device is gone, or the pipe failed.
    Link(crate::Error),
    /// The handshake was not answered as it should have been.
    NoHello,
    /// A panel of a model that is not known.
    Unknown(Hello),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Refused(r) => r.fmt(f),
            Trouble::Link(e) => write!(f, "{}", e.message()),
            Trouble::NoHello => f.write_str("the screen did not answer"),
            Trouble::Unknown(h) => write!(f, "a screen of a model not known ({})", h.model),
        }
    }
}

impl From<Refused> for Trouble {
    fn from(r: Refused) -> Self {
        Trouble::Refused(r)
    }
}

impl From<crate::Error> for Trouble {
    fn from(e: crate::Error) -> Self {
        Trouble::Link(e)
    }
}

/// A conversation with one screen.
pub struct Session<L> {
    link: L,
    hello: Option<Hello>,
    /// Pictures without an answer, in a row.
    missed: u32,
}

impl<L: Link> Session<L> {
    pub fn new(link: L) -> Self {
        Self {
            link,
            hello: None,
            missed: 0,
        }
    }

    /// What the screen said of itself, once it did.
    pub fn said(&self) -> Option<Hello> {
        self.hello
    }

    pub fn link(&mut self) -> &mut L {
        &mut self.link
    }

    /// Makes the handshake.
    pub fn hello(&mut self) -> Result<Hello, Trouble> {
        self.hello = None;
        self.missed = 0;
        let h = handshake();
        self.link.put(Checked::new(&h)?)?;
        let mut reply = [0u8; PACKET];
        let n = self.link.get(&mut reply, HELLO_MS)?;
        let said = hello(&reply[..n]).ok_or(Trouble::NoHello)?;
        if said.panel().is_none() {
            return Err(Trouble::Unknown(said));
        }
        self.hello = Some(said);
        Ok(said)
    }

    /// Sends a picture (after the handshake, when that is still to be made); whether the
    /// screen said it took it. After [`MISSES`] pictures in a row that it didn't, the next
    /// one starts with the handshake again.
    pub fn show(&mut self, jpeg: &[u8]) -> Result<bool, Trouble> {
        let buf = chunks(jpeg)?;
        if self.hello.is_none() {
            self.hello()?;
        }
        for w in writes(&buf) {
            self.link.put(Checked::new(w)?)?;
        }
        let mut reply = [0u8; PACKET];
        let n = self.link.get(&mut reply, ACK_MS)?;
        if is_ack(&reply[..n]) {
            self.missed = 0;
            return Ok(true);
        }
        self.missed += 1;
        if self.missed >= MISSES {
            self.hello = None;
        }
        Ok(false)
    }
}

/// A picture (premultiplied BGRA, as `crow_render::Pixels` has it) upside down: the panel is
/// built in the other way round.
pub fn turn_around(bgra: &mut [u8]) {
    let (pixels, _) = bgra.as_chunks_mut::<4>();
    pixels.reverse();
}

/// A picture as bright as `percent` of what it was: the panel has no light of its own to dim.
pub fn dim(bgra: &mut [u8], percent: u32) {
    if percent >= 100 {
        return;
    }
    let f = percent.min(100);
    for p in bgra.as_chunks_mut::<4>().0 {
        for c in &mut p[..3] {
            *c = (u32::from(*c) * f / 100) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer of a real 9.16" bar (thermalright-trcc-linux, issue 207).
    fn real_reply() -> Vec<u8> {
        let hex = "03ff0000000000000100000000000000c5c493e00100020080070000e0010000\
                   32000000000000000000000012000000";
        let mut b: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        b.resize(PACKET, 0);
        b
    }

    #[test]
    fn the_handshake_is_as_trcc_sends_it() {
        let h = handshake();
        assert_eq!(h.len(), 2048);
        assert_eq!(&h[..9], &[0x02, 0xFF, 0, 0, 0, 0, 0, 0, 0x01]);
        assert!(h[9..].iter().all(|&b| b == 0));
        assert!(Checked::new(&h).is_ok());
    }

    #[test]
    fn the_real_answer_is_read() {
        let h = hello(&real_reply()).unwrap();
        assert_eq!(h.id, u32::from_le_bytes([0xc5, 0xc4, 0x93, 0xe0]));
        assert_eq!((h.model, h.sub), (1, 3));
        assert_eq!(h.said, (1920, 462));
        assert_eq!(h.panel(), Some(Panel::BAR));
        assert!(!h.turned(), "SUB 3: TRCC sends it as it is");
        // Without the size fields, and short ones.
        let short = &real_reply()[..23];
        assert_eq!(hello(short).unwrap().said, (0, 0));
        assert!(hello(&real_reply()[..22]).is_none());
        let mut wrong = real_reply();
        wrong[8] = 3;
        assert!(hello(&wrong).is_none());
        assert!(hello(&[]).is_none());
    }

    #[test]
    fn models_and_the_turn() {
        let mut r = real_reply();
        for (model, size) in [(0, (1920, 462)), (3, (1920, 462)), (4, (1280, 480))] {
            r[20] = model;
            let p = hello(&r).unwrap().panel().unwrap();
            assert_eq!((p.width, p.height), size);
        }
        r[20] = 5;
        assert_eq!(hello(&r).unwrap().panel().unwrap().height, 440);
        r[20] = 6;
        assert_eq!(hello(&r).unwrap().panel(), None);
        for (b22, turned) in [(0, true), (1, false), (2, false), (3, false), (4, true)] {
            r[22] = b22;
            assert_eq!(hello(&r).unwrap().turned(), turned, "SUB {}", b22 + 1);
        }
        r[22] = 255;
        assert_eq!(hello(&r).unwrap().sub, 0);
    }

    #[test]
    fn acks() {
        assert!(is_ack(&real_reply()));
        assert!(is_ack(&[3, 0xFF, 0, 0, 0, 0, 0, 0, 1]));
        assert!(!is_ack(&[3, 0xFF, 0, 0, 0, 0, 0, 0]));
        assert!(!is_ack(&[3, 0xFF, 0, 0, 0, 0, 0, 0, 3]));
        assert!(!is_ack(&[]));
    }

    fn jpeg(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8 | 1).collect()
    }

    #[test]
    fn chunks_carry_the_picture() {
        let j = jpeg(1000);
        let buf = chunks(&j).unwrap();
        // 1000 = 496 + 496 + 8: three chunks, one empty after them.
        assert_eq!(buf.len(), 4 * PACKET);
        for (i, c) in buf.chunks(PACKET).take(3).enumerate() {
            assert_eq!(&c[..2], &[0x01, 0xFF]);
            assert_eq!(u32::from_le_bytes(c[2..6].try_into().unwrap()), 1000);
            assert_eq!(u16_at(c, 6), [496, 496, 8][i]);
            assert_eq!(c[8], 1);
            assert_eq!(u16_at(c, 9), 3);
            assert_eq!(u16_at(c, 11), i);
            assert_eq!(&c[13..16], &[0, 0, 0]);
        }
        let back: Vec<u8> = buf
            .chunks(PACKET)
            .take(3)
            .flat_map(|c| c[HEADER..HEADER + u16_at(c, 6)].to_vec())
            .collect();
        assert_eq!(back, j);
        assert!(buf[3 * PACKET..].iter().all(|&b| b == 0));
        assert!(buf[2 * PACKET + HEADER + 8..3 * PACKET].iter().all(|&b| b == 0));
    }

    #[test]
    fn counts_and_padding_at_the_edges() {
        for (len, real, padded) in [
            (1, 1, 4),
            (495, 1, 4),
            (497, 2, 4),
            (4 * 496 - 1, 4, 4),
            (4 * 496 + 1, 5, 8),
            (8 * 496 - 1, 8, 8),
            (230_000, 464, 464),
            (MOST_JPEG, 908, 908),
        ] {
            let buf = chunks(&jpeg(len)).unwrap();
            assert_eq!(buf.len(), padded * PACKET, "{len}");
            assert_eq!(u16_at(&buf, 9), real, "{len}");
            assert_eq!(buf.len() % 2048, 0);
            let ws: Vec<usize> = writes(&buf).map(<[u8]>::len).collect();
            assert!(ws[..ws.len() - 1].iter().all(|&w| w == WRITE));
            assert!([2048, WRITE].contains(ws.last().unwrap()));
            for w in writes(&buf) {
                assert_eq!(check(w), Ok(()), "{len}");
            }
        }
    }

    #[test]
    fn a_whole_number_of_chunks_gets_one_byte_more() {
        for n in [1, 4, 5] {
            let buf = chunks(&jpeg(n * DATA)).unwrap();
            let total = u32::from_le_bytes(buf[2..6].try_into().unwrap()) as usize;
            assert_eq!(total, n * DATA + 1);
            assert_eq!(u16_at(&buf, 9), n + 1);
            let last = &buf[n * PACKET..(n + 1) * PACKET];
            assert_eq!((u16_at(last, 6), last[HEADER]), (1, 0));
        }
    }

    #[test]
    fn empty_and_huge_pictures_are_refused() {
        assert_eq!(chunks(&[]), Err(Refused::Length(0)));
        let big = jpeg(MOST_JPEG + 1);
        assert_eq!(chunks(&big), Err(Refused::Length(MOST_JPEG + 1)));
    }

    #[test]
    fn forbidden_packets_are_refused() {
        // The firmware's update: a chunk with command 3, and the handshake that asks for it.
        let mut ota = chunks(&jpeg(1000)).unwrap();
        ota[8] = 3;
        assert_eq!(check(&ota[..2048]), Err(Refused::Command(3)));
        let mut ask = handshake();
        ask[8] = 3;
        assert_eq!(check(&ask), Err(Refused::Command(3)));
        // Every command but 1, in either kind.
        for cmd in (0..=255u8).filter(|c| *c != 1) {
            let mut h = handshake();
            h[8] = cmd;
            assert!(Checked::new(&h).is_err(), "{cmd}");
            let mut c = chunks(&jpeg(600)).unwrap();
            c[8] = cmd;
            assert!(Checked::new(&c).is_err(), "{cmd}");
            // In a later chunk of the same write.
            let mut c = chunks(&jpeg(600)).unwrap();
            c[PACKET + 8] = cmd;
            assert!(Checked::new(&c).is_err(), "later {cmd}");
        }
        // Other kinds, and first bytes that differ.
        for (a, b) in [(0x01, 0xFE), (0x02, 0x00), (0x03, 0xFF), (0xFF, 0x01), (0, 0)] {
            let mut h = handshake();
            (h[0], h[1]) = (a, b);
            assert!(Checked::new(&h).is_err(), "{a:02x} {b:02x}");
        }
        // A handshake with anything else in it, or of another length.
        let mut h = handshake();
        h[100] = 1;
        assert_eq!(check(&h), Err(Refused::Header));
        assert_eq!(check(&handshake()[..512]), Err(Refused::Length(512)));
        let mut long = handshake();
        long.push(0);
        assert_eq!(check(&long), Err(Refused::Length(2049)));
        // Chunks: too much at once, not whole packets, nonsense counts, empty ones first.
        let buf = chunks(&jpeg(20 * 496)).unwrap();
        assert_eq!(check(&buf[..8192]), Err(Refused::Length(8192)));
        assert_eq!(check(&buf[..600]), Err(Refused::Length(600)));
        let mut c = chunks(&jpeg(600)).unwrap();
        c[11] = 9; // index past the count
        assert_eq!(check(&c), Err(Refused::Header));
        let mut c = chunks(&jpeg(600)).unwrap();
        c[14] = 1;
        assert_eq!(check(&c), Err(Refused::Header));
        let mut c = chunks(&jpeg(600)).unwrap();
        c[PACKET - 1] = 0; // fine: data
        c[4] = 1; // a total the count does not fit
        assert_eq!(check(&c), Err(Refused::Header));
        let mut c = chunks(&jpeg(600)).unwrap();
        c.copy_within(0..PACKET, 2 * PACKET);
        c[..PACKET].fill(0);
        assert!(check(&c).is_err());
        assert_eq!(check(&[0; 2048]), Err(Refused::Command(0)));
        assert_eq!(check(&[1, 0xFF]), Err(Refused::Length(2)));
        assert_eq!(check(&[]), Err(Refused::Length(0)));
    }

    /// A screen in memory: answers as told, and keeps what it was sent.
    #[derive(Default)]
    struct Fake {
        sent: Vec<Vec<u8>>,
        /// What it answers, in turn; when none are left, nothing.
        answers: std::collections::VecDeque<Vec<u8>>,
        gone: bool,
    }

    impl Link for Fake {
        fn put(&mut self, what: Checked<'_>) -> crate::Result<()> {
            if self.gone {
                return Err(crate::Error::empty());
            }
            self.sent.push(what.bytes().to_vec());
            Ok(())
        }

        fn get(&mut self, into: &mut [u8], _ms: u32) -> crate::Result<usize> {
            let Some(a) = self.answers.pop_front() else {
                return Ok(0);
            };
            let n = a.len().min(into.len());
            into[..n].copy_from_slice(&a[..n]);
            Ok(n)
        }
    }

    fn ack() -> Vec<u8> {
        let mut a = vec![0; PACKET];
        (a[0], a[1], a[8]) = (3, 0xFF, 1);
        a
    }

    #[test]
    fn a_session_greets_shows_and_greets_again() {
        let mut fake = Fake::default();
        fake.answers.push_back(real_reply());
        fake.answers.push_back(ack());
        let mut s = Session::new(fake);
        // The first picture starts with the handshake.
        assert_eq!(s.show(&jpeg(5000)).unwrap(), true);
        assert_eq!(s.said().unwrap().model, 1);
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake());
        // 5000 bytes: 11 chunks, 12 with padding: one write of 4096, one of 2048.
        assert_eq!(sent[1..].iter().map(Vec::len).collect::<Vec<_>>(), [4096, 2048]);
        // Pictures without answers: the fifth has the next start with the handshake.
        for i in 0..MISSES {
            assert_eq!(s.show(&jpeg(100)).unwrap(), false);
            assert_eq!(s.said().is_some(), i + 1 < MISSES);
        }
        s.link().sent.clear();
        s.link().answers.push_back(real_reply());
        s.link().answers.push_back(ack());
        assert_eq!(s.show(&jpeg(100)).unwrap(), true);
        assert_eq!(s.link().sent[0], handshake());
        assert_eq!(s.link().sent.len(), 2);
        // An answer in between counts the misses from nothing again.
        for _ in 0..MISSES - 1 {
            s.show(&jpeg(100)).unwrap();
        }
        s.link().answers.push_back(ack());
        assert!(s.show(&jpeg(100)).unwrap());
        assert!(!s.show(&jpeg(100)).unwrap());
        assert!(s.said().is_some());
    }

    #[test]
    fn a_session_without_a_screen() {
        // No answer to the handshake: nothing else is sent.
        let mut s = Session::new(Fake::default());
        assert!(matches!(s.show(&jpeg(100)), Err(Trouble::NoHello)));
        assert_eq!(s.link().sent.len(), 1);
        // A model that is not known: no picture.
        let mut r = real_reply();
        r[20] = 9;
        s.link().answers.push_back(r);
        assert!(matches!(s.show(&jpeg(100)), Err(Trouble::Unknown(_))));
        assert_eq!(s.link().sent.len(), 2);
        // Unplugged.
        s.link().gone = true;
        assert!(matches!(s.show(&jpeg(100)), Err(Trouble::Link(_))));
        // A picture that may not go is refused before anything is sent.
        s.link().gone = false;
        s.link().sent.clear();
        assert!(matches!(s.show(&[]), Err(Trouble::Refused(_))));
        assert!(s.link().sent.is_empty());
    }

    #[test]
    fn turned_and_dimmed() {
        let mut p = vec![1, 2, 3, 255, 10, 20, 30, 255, 100, 200, 250, 128];
        turn_around(&mut p);
        assert_eq!(p, [100, 200, 250, 128, 10, 20, 30, 255, 1, 2, 3, 255]);
        dim(&mut p, 50);
        assert_eq!(&p[..4], &[50, 100, 125, 128]);
        let before = p.clone();
        dim(&mut p, 100);
        assert_eq!(p, before);
        dim(&mut p, 0);
        assert!(p.chunks(4).all(|c| c[..3] == [0, 0, 0]));
    }
}
