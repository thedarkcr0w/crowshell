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
//! The protocol is TRCC 2.1.6's (`USBLCDNEW.dll`, `ThreadSendDeviceDataLY`), as InfoPanel
//! speaks it on Windows to this very device (`DoWinUsbTrofeoBulkProtocol`), and as
//! thermalright-trcc-linux (`ly_lcd.py`) and turing-smart-screen (`TrofeoVisionLy`) read it:
//!
//! - handshake: 2048 bytes out while 512 are read back (`03 FF`, byte 8 `01`); byte 20 is
//!   the model, byte 22 + 1 the "SUB" that says which way up the panel is built in;
//! - a picture: one baseline JPEG of the whole panel, in 512-byte chunks of a 16-byte header
//!   and up to 496 bytes of it, padded with empty chunks to a multiple of four, written 4096
//!   bytes at a time; then 512 bytes are read back;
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
/// How long the answer to the handshake, and to a picture, may take (InfoPanel's).
pub const HELLO_MS: u32 = 10_000;
pub const ACK_MS: u32 = 500;
/// Pictures without an answer in a row, after which the screen is opened again (InfoPanel).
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
            rest.clone()
                .all(|&x| x == 0)
                .then_some(())
                .ok_or(Refused::Header)
        }
        (0x01, 0xFF) => check_chunks(b),
        (x, y) => Err(Refused::Kind(x, y)),
    }
}

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

fn check_chunks(b: &[u8]) -> Result<(), Refused> {
    if !b.len().is_multiple_of(PACKET) || b.len() > WRITE {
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
        let sane = (1..=MOST_JPEG).contains(&total)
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
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Hello {
    /// It answered at all. A panel that didn't is spoken to anyway, as InfoPanel does, and
    /// taken for the 9.16" bar.
    pub answered: bool,
    /// The answer began `03 FF`, byte 8 `01`, as it should (otherwise only noted).
    pub proper: bool,
    /// Bytes 16 to 19: InfoPanel calls them the serial number.
    pub id: u32,
    /// Byte 20: 3 or less is the 9.16" bar, 4 the 6.86", 5 the 11.3".
    pub model: u8,
    /// Byte 22 + 1, as TRCC counts it: how the panel is built in.
    pub sub: u8,
    /// What bytes 24 to 31 say of its size (480 or 599 rows: nobody goes by them).
    pub said: (u32, u32),
}

/// What a panel is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Panel {
    pub name: &'static str,
    pub width: u32,
    /// The rows a picture has (InfoPanel's 480).
    pub height: u32,
    /// The rows Thermalright's own app sends: some panels have no more, and a taller picture
    /// wraps around to their top or flickers.
    pub short: u32,
}

impl Panel {
    /// The Trofeo Vision 9.16" bar, both firmwares (that say 480 and 599 rows).
    pub const BAR: Panel = Panel {
        name: "Thermalright 9.16\u{201d} bar",
        width: 1920,
        height: 480,
        short: 462,
    };

    /// The rows a picture has.
    pub fn rows(&self, short: bool) -> u32 {
        if short { self.short } else { self.height }
    }
}

impl Hello {
    /// The panel, if it is one CrowShell draws for: the 9.16" bar. The 6.86" and the 11.3"
    /// (models 4 and 5) say so in their answer, and are left alone until someone tries them.
    pub fn panel(&self) -> Option<Panel> {
        match (self.answered, self.model) {
            (false, _) | (true, 0..=3) => Some(Panel::BAR),
            _ => None,
        }
    }

    /// What the panel is, in words, also when it is none of those drawn for.
    pub fn name(&self) -> String {
        match (self.answered, self.model) {
            (false, _) => "Thermalright Trofeo Vision (it did not say which)".into(),
            (true, 0..=3) => Panel::BAR.name.into(),
            (true, 4) => "Thermalright 6.86\u{201d} screen".into(),
            (true, 5) => "Thermalright 11.3\u{201d} bar".into(),
            (true, m) => format!("Thermalright screen of model {m}"),
        }
    }

    /// How far pictures are turned (clockwise, in degrees) to stand upright, unless the user
    /// said otherwise: half way round unless SUB is 2, 3 or 4 (TRCC's table for the wide
    /// panels; turing-smart-screen says 2 and 4, InfoPanel leaves it to the user).
    pub fn turn(&self) -> u32 {
        if !self.answered || matches!(self.sub, 2..=4) {
            0
        } else {
            180
        }
    }
}

/// What the answer to the handshake says (pure). `None`: there was no answer.
pub fn hello(reply: &[u8]) -> Option<Hello> {
    if reply.is_empty() {
        return None;
    }
    let byte = |at: usize| reply.get(at).copied().unwrap_or(0);
    let word = |at: usize| {
        reply
            .get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    Some(Hello {
        answered: true,
        proper: (byte(0), byte(1), byte(8)) == (0x03, 0xFF, 0x01),
        id: word(16),
        model: byte(20),
        sub: byte(22).wrapping_add(1),
        said: (word(24), word(28)),
    })
}

/// Whether the answer to a picture is the echo it should be (InfoPanel takes any answer).
pub fn is_ack(reply: &[u8]) -> bool {
    reply.len() > 8 && (reply[0], reply[1], reply[8]) == (0x03, 0xFF, 0x01)
}

/// A JPEG in chunks as they are sent: as many as it takes (the last one has what is left,
/// 496 bytes when it comes out even), padded with empty ones to a multiple of four, as
/// InfoPanel and TRCC send it. Empty and too large ones are refused.
pub fn chunks(jpeg: &[u8]) -> Result<Vec<u8>, Refused> {
    let total = jpeg.len();
    if total == 0 || total > MOST_JPEG {
        return Err(Refused::Length(total));
    }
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
        c[HEADER..HEADER + len].copy_from_slice(&jpeg[from..from + len]);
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
    /// Sends and reads one packet with the reading already waiting while it is sent, as TRCC
    /// and InfoPanel make the handshake; how many bytes came.
    fn exchange(&mut self, what: Checked<'_>, into: &mut [u8], ms: u32) -> crate::Result<usize> {
        self.put(what)?;
        self.get(into, ms)
    }
}

/// What went wrong.
#[derive(Debug)]
pub enum Trouble {
    Refused(Refused),
    /// The device is gone, or the pipe failed.
    Link(crate::Error),
    /// [`MISSES`] pictures in a row were not answered: the screen is closed and opened again.
    Silent,
    /// A panel that is not the 9.16" bar.
    Unknown(Hello),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Refused(r) => r.fmt(f),
            Trouble::Link(e) => write!(f, "{}", e.message()),
            Trouble::Silent => f.write_str("the screen stopped answering"),
            Trouble::Unknown(h) => write!(f, "{}: not supported yet", h.name()),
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

/// A conversation with one screen, from its handshake until it fails.
pub struct Session<L> {
    link: L,
    hello: Hello,
    /// Pictures without an answer, in a row.
    missed: u32,
}

impl<L: Link> Session<L> {
    /// Makes the handshake (the caller waited 50 ms after opening the screen, as TRCC does).
    /// No answer is no reason to stop: InfoPanel goes on, and so does this.
    pub fn start(mut link: L) -> Result<Self, Trouble> {
        let h = handshake();
        let mut reply = [0u8; PACKET];
        let n = link.exchange(Checked::new(&h)?, &mut reply, HELLO_MS)?;
        let said = hello(&reply[..n]).unwrap_or_default();
        if said.panel().is_none() {
            return Err(Trouble::Unknown(said));
        }
        Ok(Self {
            link,
            hello: said,
            missed: 0,
        })
    }

    /// What the screen said of itself.
    pub fn said(&self) -> Hello {
        self.hello
    }

    pub fn link(&mut self) -> &mut L {
        &mut self.link
    }

    /// Sends a picture; whether the screen answered. After [`MISSES`] pictures in a row that
    /// it didn't, [`Trouble::Silent`]: the screen is to be closed and opened again.
    pub fn show(&mut self, jpeg: &[u8]) -> Result<bool, Trouble> {
        let buf = chunks(jpeg)?;
        for w in writes(&buf) {
            self.link.put(Checked::new(w)?)?;
        }
        let mut reply = [0u8; PACKET];
        if self.link.get(&mut reply, ACK_MS)? > 0 {
            self.missed = 0;
            return Ok(true);
        }
        self.missed += 1;
        if self.missed >= MISSES {
            return Err(Trouble::Silent);
        }
        Ok(false)
    }
}

/// A picture of `w` x `h` (premultiplied BGRA, as `crow_render::Pixels` has it) turned
/// clockwise by `degrees` (0, 90, 180 or 270); and its size then.
pub fn turn(bgra: &[u8], w: u32, h: u32, degrees: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (w as usize, h as usize);
    let px = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        [bgra[i], bgra[i + 1], bgra[i + 2], bgra[i + 3]]
    };
    let mut out = Vec::with_capacity(bgra.len());
    match degrees % 360 {
        90 => {
            // A row of the result is a column of the picture, from its bottom.
            for x in 0..w {
                for y in (0..h).rev() {
                    out.extend_from_slice(&px(x, y));
                }
            }
            (out, h as u32, w as u32)
        }
        180 => {
            out.extend_from_slice(bgra);
            out.as_chunks_mut::<4>().0.reverse();
            (out, w as u32, h as u32)
        }
        270 => {
            for x in (0..w).rev() {
                for y in 0..h {
                    out.extend_from_slice(&px(x, y));
                }
            }
            (out, h as u32, w as u32)
        }
        _ => (bgra.to_vec(), w as u32, h as u32),
    }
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
        assert!(h.answered && h.proper);
        assert_eq!(h.id, u32::from_le_bytes([0xc5, 0xc4, 0x93, 0xe0]));
        assert_eq!((h.model, h.sub), (1, 3));
        assert_eq!(h.said, (1920, 480));
        assert_eq!(h.panel(), Some(Panel::BAR));
        assert_eq!((Panel::BAR.rows(true), Panel::BAR.rows(false)), (462, 480));
        assert_eq!(h.turn(), 0, "SUB 3: TRCC sends it as it is");
        // Short answers and odd ones are read as far as they go, and only noted.
        let short = hello(&real_reply()[..21]).unwrap();
        assert_eq!((short.model, short.sub, short.said), (1, 1, (0, 0)));
        let mut odd = real_reply();
        odd[8] = 3;
        let odd = hello(&odd).unwrap();
        assert!(odd.answered && !odd.proper && odd.panel().is_some());
        // No answer at all: the 9.16" bar, as it is.
        assert!(hello(&[]).is_none());
        let none = Hello::default();
        assert_eq!((none.panel(), none.turn()), (Some(Panel::BAR), 0));
    }

    #[test]
    fn models_and_the_turn() {
        let mut r = real_reply();
        for model in 0..=3 {
            r[20] = model;
            assert_eq!(hello(&r).unwrap().panel(), Some(Panel::BAR));
        }
        for model in [4, 5, 6, 255] {
            r[20] = model;
            let h = hello(&r).unwrap();
            assert_eq!(h.panel(), None, "{model}");
            assert!(!h.name().is_empty());
        }
        r[20] = 1;
        for (b22, turn) in [(0, 180), (1, 0), (2, 0), (3, 0), (4, 180)] {
            r[22] = b22;
            assert_eq!(hello(&r).unwrap().turn(), turn, "SUB {}", b22 + 1);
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
        assert!(
            buf[2 * PACKET + HEADER + 8..3 * PACKET]
                .iter()
                .all(|&b| b == 0)
        );
    }

    #[test]
    fn counts_and_padding_at_the_edges() {
        for (len, real, padded) in [
            (1, 1, 4),
            (495, 1, 4),
            (496, 1, 4),
            (497, 2, 4),
            (4 * 496, 4, 4),
            (4 * 496 + 1, 5, 8),
            (8 * 496, 8, 8),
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
    fn a_whole_number_of_chunks_ends_with_a_full_one() {
        for n in [1, 4, 5] {
            let buf = chunks(&jpeg(n * DATA)).unwrap();
            assert_eq!(
                u32::from_le_bytes(buf[2..6].try_into().unwrap()) as usize,
                n * DATA
            );
            assert_eq!(u16_at(&buf, 9), n);
            let last = &buf[(n - 1) * PACKET..n * PACKET];
            assert_eq!(u16_at(last, 6), DATA);
            assert_eq!(u16_at(last, 11), n - 1);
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
        for (a, b) in [
            (0x01, 0xFE),
            (0x02, 0x00),
            (0x03, 0xFF),
            (0xFF, 0x01),
            (0, 0),
        ] {
            let mut h = handshake();
            (h[0], h[1]) = (a, b);
            assert!(Checked::new(&h).is_err(), "{a:02x} {b:02x}");
            let mut c = chunks(&jpeg(600)).unwrap();
            (c[PACKET], c[PACKET + 1]) = (a, b);
            assert!(Checked::new(&c).is_err(), "later {a:02x} {b:02x}");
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
        c[4] = 1; // a total the count does not fit
        assert_eq!(check(&c), Err(Refused::Header));
        let mut c = chunks(&jpeg(600)).unwrap();
        c[PACKET + HEADER + 200] = 7; // past the data of the last chunk
        assert_eq!(check(&c), Err(Refused::Header));
        let mut c = chunks(&jpeg(600)).unwrap();
        c.copy_within(0..PACKET, 2 * PACKET);
        c[..PACKET].fill(0);
        assert!(check(&c).is_err());
        let mut c = chunks(&jpeg(600)).unwrap();
        c[PACKET..2 * PACKET].fill(0);
        c.copy_within(0..PACKET, 2 * PACKET);
        assert_eq!(check(&c), Err(Refused::Order));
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
    fn a_session_greets_shows_and_gives_up() {
        let mut fake = Fake::default();
        fake.answers.push_back(real_reply());
        fake.answers.push_back(ack());
        let mut s = Session::start(fake).unwrap();
        assert_eq!(s.said().model, 1);
        assert!(s.show(&jpeg(5000)).unwrap());
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake());
        // 5000 bytes: 11 chunks, 12 with padding: one write of 4096, one of 2048.
        assert_eq!(
            sent[1..].iter().map(Vec::len).collect::<Vec<_>>(),
            [4096, 2048]
        );
        // An answer in between counts the misses from nothing again.
        for _ in 0..MISSES - 1 {
            assert!(!s.show(&jpeg(100)).unwrap());
        }
        s.link().answers.push_back(vec![9]); // any answer counts, as in InfoPanel
        assert!(s.show(&jpeg(100)).unwrap());
        // Then five without: the screen is to be opened again.
        for _ in 0..MISSES - 1 {
            assert!(!s.show(&jpeg(100)).unwrap());
        }
        assert!(matches!(s.show(&jpeg(100)), Err(Trouble::Silent)));
    }

    #[test]
    fn a_session_with_a_quiet_or_odd_screen() {
        // No answer to the handshake: it goes on, taking the 9.16" bar.
        let mut s = Session::start(Fake::default()).unwrap();
        assert!(!s.said().answered);
        assert_eq!(s.said().panel(), Some(Panel::BAR));
        assert_eq!(s.link().sent.len(), 1);
        // A picture that may not go is refused before anything is sent.
        assert!(matches!(s.show(&[]), Err(Trouble::Refused(_))));
        assert_eq!(s.link().sent.len(), 1);
        // Unplugged.
        s.link().gone = true;
        assert!(matches!(s.show(&jpeg(100)), Err(Trouble::Link(_))));
        // Another model: only the handshake was sent.
        let mut r = real_reply();
        r[20] = 5;
        let mut fake = Fake::default();
        fake.answers.push_back(r);
        assert!(matches!(Session::start(fake), Err(Trouble::Unknown(_))));
        // Gone before the handshake.
        let fake = Fake {
            gone: true,
            ..Default::default()
        };
        assert!(matches!(Session::start(fake), Err(Trouble::Link(_))));
    }

    #[test]
    fn turned_and_dimmed() {
        // 3 x 2: a b c / d e f, one byte each (all four the same).
        let px = |v: u8| [v, v, v, v];
        let pic: Vec<u8> = [1, 2, 3, 4, 5, 6].into_iter().flat_map(px).collect();
        let firsts = |v: &[u8]| v.chunks(4).map(|c| c[0]).collect::<Vec<_>>();
        let (r, w, h) = turn(&pic, 3, 2, 0);
        assert_eq!((firsts(&r), w, h), (vec![1, 2, 3, 4, 5, 6], 3, 2));
        let (r, w, h) = turn(&pic, 3, 2, 180);
        assert_eq!((firsts(&r), w, h), (vec![6, 5, 4, 3, 2, 1], 3, 2));
        // Clockwise: the left column, from the bottom, is the top row.
        let (r, w, h) = turn(&pic, 3, 2, 90);
        assert_eq!((firsts(&r), w, h), (vec![4, 1, 5, 2, 6, 3], 2, 3));
        let (r, w, h) = turn(&pic, 3, 2, 270);
        assert_eq!((firsts(&r), w, h), (vec![3, 6, 2, 5, 1, 4], 2, 3));
        let mut p = vec![100, 200, 250, 128];
        dim(&mut p, 50);
        assert_eq!(p, [50, 100, 125, 128]);
        dim(&mut p, 100);
        assert_eq!(p, [50, 100, 125, 128]);
        dim(&mut p, 0);
        assert_eq!(p, [0, 0, 0, 128]);
    }
}
