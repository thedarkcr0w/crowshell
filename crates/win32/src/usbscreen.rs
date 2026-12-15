//! USB screens that are no display of Windows': Thermalright's LCD screens on coolers, pumps
//! and cases, which are sent whole pictures over USB. What goes over the wire, as pure
//! functions, and a [`Session`] that speaks it over any [`Link`]; [`crate::winusb`] has the
//! links to real devices (WinUSB pipes, or Windows' HID driver).
//!
//! Five protocols ([`Wire`]), each from Thermalright's own TRCC (`USBLCDNEW.dll`, read by
//! thermalright-trcc-linux, `doc/PROTOCOL_USBLCDNEW.md`) and from InfoPanel
//! (`ThermalrightPanelDeviceTask.cs`), which speaks them on Windows:
//!
//! - [`Wire::Ly`], 0416:5408, the Trofeo Vision bars (`ThreadSendDeviceDataLY`): below;
//! - [`Wire::Ly1`], 0416:5409, their variant (`ThreadSendDeviceDataLY1`): below;
//! - [`Wire::Hid`], 0416:5302, `DA DB DC DD` (`ThreadSendDeviceDataH`): [`hid`];
//! - [`Wire::Ali`], 0416:5406, `F5` (`ThreadSendDeviceDataALi`): [`ali`];
//! - [`Wire::Bulk`], 87AD:70DB, `12 34 56 78` (`ThreadSendDeviceData`): [`bulk`].
//!
//! The same design for each: a [`Link`] takes nothing but a [`Checked`] buffer, and only
//! [`Checked::new`] makes one, after that protocol's own check looked at every byte that tells
//! the firmware what to do. Only its handshake and its pictures pass; every other command
//! (firmware updates, logos, flash writes, settings, anything the sources call dangerous or
//! don't know) is refused by construction, and each protocol has a test that tries every other
//! value of its command bytes. Nothing here sends control transfers, resets or aborts pipes.
//!
//! Which screen a protocol's answer names, and how big, comes from a table per protocol
//! ([`Hello::panel`]). Where the sources disagree on a model, it is left out and said to be
//! not supported; every model but the 9.16" bar is marked untested on hardware
//! ([`Panel::untested`]).
//!
//! The LY protocol, which the 9.16" bar speaks and CrowShell has tried on one:
//!
//! - handshake: 2048 bytes out while 512 are read back (`03 FF`, byte 8 `01`); byte 20 is
//!   the model, byte 22 + 1 the "SUB" that says which way up the panel is built in;
//! - a picture: one baseline JPEG of the whole panel, in 512-byte chunks of a 16-byte header
//!   and up to 496 bytes of it, padded with empty chunks to a multiple of four, written 4096
//!   bytes at a time; then 512 bytes are read back;
//! - the panel shows its own logo two or three seconds after the last picture: it is sent
//!   again before that.
//!
//! LY1 is the same with a 512-byte handshake, byte 8 = 2 in the chunks and no empty chunks
//! (USBLCDNEW and InfoPanel; thermalright-trcc-linux sends the 2048-byte handshake: the
//! 512 of the other two is used).

use core::fmt;

#[path = "usbscreen_ali.rs"]
pub mod ali;
#[path = "usbscreen_bulk.rs"]
pub mod bulk;
#[path = "usbscreen_hid.rs"]
pub mod hid;

/// Thermalright's (Winbond's) vendor id, and the Trofeo Vision's "LY" product.
pub const VENDOR: u16 = 0x0416;
pub const PRODUCT_LY: u16 = 0x5408;
pub const PRODUCT_LY1: u16 = 0x5409;

/// A packet of the bulk pipes (high speed).
pub const PACKET: usize = 512;
/// A chunk's header, and the bytes of the picture after it.
pub const HEADER: usize = 16;
pub const DATA: usize = PACKET - HEADER;
/// The handshake that is sent (LY).
pub const HANDSHAKE_LEN: usize = 2048;
/// LY1's handshake (USBLCDNEW, InfoPanel).
pub const HANDSHAKE_LY1_LEN: usize = 512;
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

/// The protocols.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Wire {
    /// 0416:5408.
    #[default]
    Ly,
    /// 0416:5409.
    Ly1,
    /// 0416:5302, through Windows' HID driver.
    Hid,
    /// 0416:5406, ALi's chip.
    Ali,
    /// 87AD:70DB, ChiZhu's.
    Bulk,
}

impl Wire {
    /// The answer to the handshake that is read, at most.
    pub fn reply_len(self) -> usize {
        match self {
            Wire::Ly | Wire::Ly1 | Wire::Hid => PACKET,
            Wire::Ali | Wire::Bulk => 1024,
        }
    }

    /// How long the answer to the handshake may take.
    pub fn hello_ms(self) -> u32 {
        match self {
            Wire::Ly | Wire::Ly1 | Wire::Ali => HELLO_MS,
            // InfoPanel's 5000 (`reader.Read(…, 5000, …)`, `ReadTimeout = 5000`).
            Wire::Hid | Wire::Bulk => 5000,
        }
    }
}

/// How the pixels of a picture go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// One baseline JPEG.
    Jpeg,
    /// Two bytes a pixel, 5 bits red, 6 green, 5 blue; `big`: the high byte first.
    Rgb565 { big: bool },
}

/// Why a buffer may not be sent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    /// Its length is none of those that are sent.
    Length(usize),
    /// Its first bytes are neither the handshake's nor a picture's.
    Kind(u8, u8),
    /// The command byte is none of those sent (LY: 3 is the firmware's update).
    Command(u8),
    /// A byte of the header that must be zero is not, or a count is impossible.
    Header,
    /// An empty chunk before a chunk of the picture.
    Order,
    /// A picture that is not of the screen's size or kind.
    Misfit,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Length(n) => write!(f, "refused: {n} bytes is no packet of a picture"),
            Refused::Kind(a, b) => write!(f, "refused: a packet that begins {a:02x} {b:02x}"),
            Refused::Command(c) => write!(f, "refused: command {c} (it is never sent)"),
            Refused::Header => f.write_str("refused: a header that is not as it must be"),
            Refused::Order => f.write_str("refused: an empty chunk before the picture's"),
            Refused::Misfit => f.write_str("refused: a picture not of the screen's size"),
        }
    }
}

/// A buffer that may be sent: a protocol's handshake, or (part of) one of its pictures. The
/// only thing a [`Link`] takes.
#[derive(Clone, Copy, Debug)]
pub struct Checked<'a> {
    bytes: &'a [u8],
    wire: Wire,
    hello: bool,
}

impl<'a> Checked<'a> {
    pub fn new(wire: Wire, b: &'a [u8]) -> Result<Self, Refused> {
        let hello = check(wire, b)?;
        Ok(Self {
            bytes: b,
            wire,
            hello,
        })
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The protocol whose check it passed.
    pub fn wire(&self) -> Wire {
        self.wire
    }

    /// Whether it is the handshake (else a picture).
    pub fn is_hello(&self) -> bool {
        self.hello
    }
}

/// Whether `b` may be sent in this protocol; `true`: it is the handshake.
pub fn check(wire: Wire, b: &[u8]) -> Result<bool, Refused> {
    match wire {
        Wire::Ly | Wire::Ly1 => check_ly(wire, b),
        Wire::Hid => hid::check(b),
        Wire::Ali => ali::check(b),
        Wire::Bulk => bulk::check(b),
    }
}

/// The command byte (byte 8) of LY's chunks: 1, and LY1's: 2 (USBLCDNEW's
/// `ThreadSendDeviceDataLY1`, InfoPanel's `TrofeoBulkLY1WriteFrame`).
fn chunk_command(wire: Wire) -> u8 {
    if wire == Wire::Ly1 { 2 } else { 1 }
}

/// The handshake of LY (2048 bytes) or LY1 (512), or up to [`WRITE`] bytes of chunks.
fn check_ly(wire: Wire, b: &[u8]) -> Result<bool, Refused> {
    if b.len() < HEADER {
        return Err(Refused::Length(b.len()));
    }
    match (b[0], b[1]) {
        (0x02, 0xFF) => {
            if b[8] != 1 {
                return Err(Refused::Command(b[8]));
            }
            let len = if wire == Wire::Ly1 {
                HANDSHAKE_LY1_LEN
            } else {
                HANDSHAKE_LEN
            };
            if b.len() != len {
                return Err(Refused::Length(b.len()));
            }
            let rest = b[2..8].iter().chain(&b[9..]);
            rest.clone()
                .all(|&x| x == 0)
                .then_some(true)
                .ok_or(Refused::Header)
        }
        (0x01, 0xFF) => check_chunks(wire, b).map(|()| false),
        (0, 0) if b.iter().all(|&x| x == 0) => Err(Refused::Command(0)),
        (x, y) => Err(Refused::Kind(x, y)),
    }
}

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn check_chunks(wire: Wire, b: &[u8]) -> Result<(), Refused> {
    if !b.len().is_multiple_of(PACKET) || b.len() > WRITE {
        return Err(Refused::Length(b.len()));
    }
    let command = chunk_command(wire);
    let mut padding = false;
    for c in b.chunks(PACKET) {
        if c.iter().all(|&x| x == 0) {
            // LY1 has no empty chunks.
            if wire == Wire::Ly1 {
                return Err(Refused::Command(0));
            }
            padding = true;
            continue;
        }
        if padding {
            return Err(Refused::Order);
        }
        if (c[0], c[1]) != (0x01, 0xFF) {
            return Err(Refused::Kind(c[0], c[1]));
        }
        if c[8] != command {
            return Err(Refused::Command(c[8]));
        }
        let total = u32_at(c, 2) as usize;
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
    // The first is never padding (its command byte was checked).
    Ok(())
}

/// A protocol's handshake.
pub fn handshake(wire: Wire) -> Vec<u8> {
    match wire {
        Wire::Ly | Wire::Ly1 => {
            let len = if wire == Wire::Ly1 {
                HANDSHAKE_LY1_LEN
            } else {
                HANDSHAKE_LEN
            };
            let mut b = vec![0u8; len];
            (b[0], b[1], b[8]) = (0x02, 0xFF, 0x01);
            b
        }
        Wire::Hid => hid::handshake(),
        Wire::Ali => ali::handshake(),
        Wire::Bulk => bulk::handshake(),
    }
}

/// What a screen said of itself in its answer to the handshake. Which bytes mean what is the
/// protocol's: [`hello`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Hello {
    pub wire: Wire,
    /// It answered at all. An LY panel that didn't is spoken to anyway, as InfoPanel does,
    /// and taken for the 9.16" bar; the others are tried again later.
    pub answered: bool,
    /// The answer began as it should (LY: `03 FF`, byte 8 `01`).
    pub proper: bool,
    /// It is still starting (87AD:70DB says so): asked again in a few seconds.
    pub booting: bool,
    /// What tells it from others of its kind (LY: bytes 16 to 19).
    pub id: u32,
    /// The byte that names the model: LY and LY1 byte 20, HID its "PM" (byte 5), ALi byte
    /// 0, 87AD:70DB its "PM" (byte 24).
    pub model: u8,
    /// The "SUB" byte, as TRCC counts it (LY: byte 22 + 1): how the panel is built in.
    pub sub: u8,
    /// 87AD:70DB: byte 28, which InfoPanel takes for the SUB (TRCC: byte 36, [`Hello::sub`]).
    pub sub28: u8,
    /// What bytes 24 to 31 say of its size (LY: 480 or 599 rows, nobody goes by them).
    pub said: (u32, u32),
    /// 87AD:70DB: its name for its firmware (bytes 4 to 19, "SSCRM-V1" …).
    pub ident: [u8; 16],
}

/// What a panel is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Panel {
    pub name: &'static str,
    /// Its size as Thermalright's app draws for it (the wide ones lying).
    pub width: u32,
    /// The rows a picture has (the 9.16" bar: InfoPanel's 480).
    pub height: u32,
    /// The rows Thermalright's own app sends where some panels have fewer than [`Self::height`]
    /// (a taller picture wraps around to their top or flickers); `height` when there is no
    /// such choice.
    pub short: u32,
    /// How far Thermalright's app turns the picture before it is sent (clockwise, degrees):
    /// a picture on the wire is this much turned from [`Self::width`] x [`Self::height`].
    pub base: u32,
    pub format: Format,
    /// The largest picture it takes, in bytes.
    pub most: usize,
    /// Never tried on such a screen: from the sources only.
    pub untested: bool,
}

impl Panel {
    /// The Trofeo Vision 9.16" bar, both firmwares (that say 480 and 599 rows).
    pub const BAR: Panel = Panel {
        name: "Thermalright 9.16\u{201d} bar",
        width: 1920,
        height: 480,
        short: 462,
        base: 0,
        format: Format::Jpeg,
        most: MOST_JPEG,
        untested: false,
    };

    /// A JPEG panel of this size, untested, with no short pictures.
    pub(crate) const fn jpeg(name: &'static str, width: u32, height: u32) -> Panel {
        Panel {
            name,
            width,
            height,
            short: height,
            base: 0,
            format: Format::Jpeg,
            most: MOST_JPEG,
            untested: true,
        }
    }

    /// An RGB565 panel of this size, untested.
    #[allow(dead_code)]
    pub(crate) const fn rgb565(name: &'static str, width: u32, height: u32, big: bool) -> Panel {
        Panel {
            name,
            width,
            height,
            short: height,
            base: 0,
            format: Format::Rgb565 { big },
            most: (width * height * 2) as usize,
            untested: true,
        }
    }

    /// With Thermalright's turn for this SUB byte ([`base_turn`]).
    pub(crate) fn turned_for(mut self, sub: u8) -> Panel {
        self.base = base_turn(self.width, self.height, self.format, sub);
        self
    }

    /// The rows a picture has.
    pub fn rows(&self, short: bool) -> u32 {
        if short { self.short } else { self.height }
    }

    /// Whether it lets the user choose fewer rows.
    pub fn has_short(&self) -> bool {
        self.short < self.height
    }

    /// The size of a picture as it is sent.
    pub fn wire(&self, short: bool) -> (u32, u32) {
        let h = self.rows(short);
        if self.base % 180 == 90 {
            (h, self.width)
        } else {
            (self.width, h)
        }
    }

    /// The size a protocol's header names for a picture of this size as it is sent: what it
    /// was before it was turned (TRCC's and InfoPanel's headers both name that).
    pub fn named(&self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.base % 180 == 90 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Whether a picture is one of this panel's.
    pub fn fits(&self, p: &Picture) -> bool {
        let size = (p.width, p.height);
        let sized = size == self.wire(true) || size == self.wire(false);
        let bytes = match self.format {
            Format::Jpeg => (1..=self.most).contains(&p.bytes.len()),
            Format::Rgb565 { .. } => p.bytes.len() == (p.width * p.height * 2) as usize,
        };
        sized && bytes && p.format == self.format
    }

    /// Whether it is square: drawn in the square, whatever its glass is.
    pub fn square(&self) -> bool {
        self.width == self.height
    }
}

/// A picture as it is sent: turned, of the size [`Panel::wire`] says.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub bytes: Vec<u8>,
}

/// The turn Thermalright's app gives a picture of `w` x `h` before it is sent, clockwise:
/// TRCC's `directionB` at orientation 0 in `ImageToJpg` (JPEG) and `ImageTo565`, as
/// thermalright-trcc-linux reads it (`core/protocol.py`, `ENCODE_ROTATIONS`), by the SUB
/// byte where TRCC asks it.
pub fn base_turn(w: u32, h: u32, format: Format, sub: u8) -> u32 {
    let jpeg = format == Format::Jpeg;
    match (w, h, jpeg) {
        (320, 320 | 240, true)
        | (480 | 360, 480 | 360, true)
        | (854 | 800 | 640, 480, true)
        | (640, 172, true) => 0,
        (1600, 720, true) => {
            if sub == 3 {
                0
            } else {
                180
            }
        }
        (1280, 480, true) => {
            if sub == 2 {
                90
            } else {
                0
            }
        }
        (960, 320, true) => {
            if sub < 5 {
                0
            } else {
                180
            }
        }
        (960, 540, true) => {
            if sub == 5 || sub == 7 {
                180
            } else {
                0
            }
        }
        // The 9.16" bar as InfoPanel draws it (480 rows) is the same panel as TRCC's 462.
        (1920, 462 | 480 | 440, true) => {
            if (2..=4).contains(&sub) {
                0
            } else {
                180
            }
        }
        (240, 240, false) | (320, 320, false) | (360, 360, false) | (480, 480, false) => 0,
        (640, 172, false) => {
            if sub == 5 {
                90
            } else {
                270
            }
        }
        // Both switches' default arm.
        _ => 90,
    }
}

/// The lowest SUB byte that says a panel of this size is built in standing (TRCC's
/// `SetThemeInfo_ThemeML`, `_PORTRAIT_MOUNT_MIN_SUB` of thermalright-trcc-linux): its
/// pictures are drawn upright and turned a quarter more.
fn standing_from(w: u32, h: u32) -> Option<u8> {
    match (w, h) {
        (640, 172) | (640, 480) | (800, 480) | (854, 480) | (960, 320) | (960, 540) => Some(5),
        (1920, 440) => Some(5),
        (1920, 462 | 480) => Some(6),
        _ => None,
    }
}

impl Hello {
    /// The panel, if it is one CrowShell draws for.
    pub fn panel(&self) -> Option<Panel> {
        match self.wire {
            Wire::Ly => ly_panel(self),
            Wire::Ly1 => ly1_panel(self),
            Wire::Hid => hid::panel(self),
            Wire::Ali => ali::panel(self),
            Wire::Bulk => bulk::panel(self),
        }
    }

    /// What the panel is, in words, also when it is none of those drawn for.
    pub fn name(&self) -> String {
        if let Some(p) = self.panel() {
            return p.name.into();
        }
        match (self.wire, self.answered, self.model) {
            (Wire::Ly, true, 4) => "Thermalright 6.86\u{201d} screen".into(),
            (Wire::Ly, true, 5) => "Thermalright 11.3\u{201d} bar".into(),
            (_, false, _) => "Thermalright screen (it did not say which)".into(),
            (_, true, m) => format!("Thermalright screen of model {m}"),
        }
    }

    /// How far pictures are turned (clockwise, in degrees) to stand upright, unless the user
    /// said otherwise: Thermalright's turn for the panel ([`base_turn`]), and a quarter more
    /// for one built in standing.
    pub fn turn(&self) -> u32 {
        let Some(p) = self.panel() else {
            return 0;
        };
        if !self.answered {
            return 0;
        }
        let standing = standing_from(p.width, p.height).is_some_and(|from| self.sub >= from);
        if !standing {
            return p.base;
        }
        // TRCC counts the user's turn down from the base, but for these two up.
        let up = matches!((p.width, p.height), (854 | 800, 480));
        (p.base + if up { 90 } else { 270 }) % 360
    }
}

/// The LY panels by byte 20 (TRCC: PM = 64 + it, 3 or less read as 1): 65 the 9.16" bar,
/// 68 the 6.86" (1280 x 480), 69 the 11.3" (1920 x 440, thermalright-trcc-linux's
/// `_FBL_192_BY_PM`). InfoPanel draws the 11.3" at 1920 x 400 (`TrofeoVision113`): the
/// sources disagree, so it gets 400 rows unless the user asks for TRCC's 440 (as the bar's
/// 462 and 480).
fn ly_panel(h: &Hello) -> Option<Panel> {
    if !h.answered {
        return Some(Panel::BAR);
    }
    let p = match h.model {
        0..=3 => Panel::BAR,
        4 => Panel::jpeg("Thermalright Trofeo Vision 6.86\u{201d}", 1280, 480),
        5 => Panel {
            short: 400,
            ..Panel::jpeg("Thermalright Trofeo Vision 11.3\u{201d}", 1920, 440)
        },
        _ => return None,
    };
    Some(p.turned_for(h.sub))
}

/// The LY1 panels: TRCC's PM is 49 + byte 20 and its SUB byte 22 (thermalright-trcc-linux,
/// `ly_lcd.py`); InfoPanel goes by the size in bytes 24 to 31 instead. Only a panel both say
/// the same of is drawn for: PM 65 or 66 (1920 x 462), 68 (1280 x 480), 69 (1920 x 440), 63
/// or 64 (1600 x 720), and only when the width it said is that panel's.
fn ly1_panel(h: &Hello) -> Option<Panel> {
    if !h.answered || !h.proper {
        return None;
    }
    let p = match h.model.checked_add(49)? {
        65 | 66 => Panel::jpeg("Thermalright Trofeo Vision 9.16\u{201d} (LY1)", 1920, 462),
        68 => Panel::jpeg("Thermalright Trofeo Vision 6.86\u{201d} (LY1)", 1280, 480),
        69 => Panel {
            short: 400,
            ..Panel::jpeg("Thermalright Trofeo Vision 11.3\u{201d} (LY1)", 1920, 440)
        },
        63 | 64 => Panel::jpeg("Thermalright screen 1600\u{d7}720 (LY1)", 1600, 720),
        _ => return None,
    };
    (h.said.0 == p.width).then(|| p.turned_for(h.sub))
}

/// What the answer to the handshake says (pure). `None`: there was no answer.
pub fn hello(wire: Wire, reply: &[u8]) -> Option<Hello> {
    if reply.is_empty() {
        return None;
    }
    Some(match wire {
        Wire::Ly | Wire::Ly1 => hello_ly(wire, reply),
        Wire::Hid => hid::hello(reply),
        Wire::Ali => ali::hello(reply),
        Wire::Bulk => bulk::hello(reply),
    })
}

/// A byte of an answer, 0 past its end.
pub(crate) fn byte(reply: &[u8], at: usize) -> u8 {
    reply.get(at).copied().unwrap_or(0)
}

/// A little-endian word of an answer, 0 where it is not whole.
pub(crate) fn word(reply: &[u8], at: usize) -> u32 {
    reply.get(at..at + 4).map_or(0, |b| u32_at(b, 0))
}

fn hello_ly(wire: Wire, reply: &[u8]) -> Hello {
    let b22 = byte(reply, 22);
    Hello {
        wire,
        answered: true,
        proper: (byte(reply, 0), byte(reply, 1), byte(reply, 8)) == (0x03, 0xFF, 0x01),
        id: word(reply, 16),
        model: byte(reply, 20),
        // LY: TRCC packs `1 + array[22]`; LY1: `array[22]` (USBLCDNEW).
        sub: if wire == Wire::Ly1 {
            b22
        } else {
            b22.wrapping_add(1)
        },
        said: (word(reply, 24), word(reply, 28)),
        ..Hello::default()
    }
}

/// Whether the answer to a picture is the echo it should be (InfoPanel takes any answer).
pub fn is_ack(reply: &[u8]) -> bool {
    reply.len() > 8 && (reply[0], reply[1], reply[8]) == (0x03, 0xFF, 0x01)
}

/// A JPEG in chunks as they are sent: as many as it takes (the last one has what is left,
/// 496 bytes when it comes out even), padded with empty ones to a multiple of four, as
/// InfoPanel and TRCC send it. Empty and too large ones are refused.
pub fn chunks(jpeg: &[u8]) -> Result<Vec<u8>, Refused> {
    chunks_of(Wire::Ly, jpeg)
}

/// LY's chunks, or LY1's (command 2, no empty chunks after them).
pub fn chunks_of(wire: Wire, jpeg: &[u8]) -> Result<Vec<u8>, Refused> {
    let total = jpeg.len();
    if total == 0 || total > MOST_JPEG {
        return Err(Refused::Length(total));
    }
    let n = total.div_ceil(DATA);
    let all = if wire == Wire::Ly1 {
        n
    } else {
        n.next_multiple_of(CHUNKS_ALIGN)
    };
    let mut buf = vec![0u8; all * PACKET];
    for (i, c) in buf.chunks_mut(PACKET).take(n).enumerate() {
        let from = i * DATA;
        let len = (total - from).min(DATA);
        (c[0], c[1], c[8]) = (0x01, 0xFF, chunk_command(wire));
        c[2..6].copy_from_slice(&(total as u32).to_le_bytes());
        c[6..8].copy_from_slice(&(len as u16).to_le_bytes());
        c[9..11].copy_from_slice(&(n as u16).to_le_bytes());
        c[11..13].copy_from_slice(&(i as u16).to_le_bytes());
        c[HEADER..HEADER + len].copy_from_slice(&jpeg[from..from + len]);
    }
    Ok(buf)
}

/// The writes of a buffer of chunks: 4096 bytes, the last one 2048 when that is what is left
/// (LY1: what is left).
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
    /// A panel CrowShell doesn't draw for.
    Unknown(Hello),
    /// No answer to the handshake, or not one as it should be: tried again later.
    Unanswered,
    /// It is still starting: asked again in a few seconds.
    Booting,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Refused(r) => r.fmt(f),
            Trouble::Link(e) => write!(f, "{}", e.message()),
            Trouble::Silent => f.write_str("the screen stopped answering"),
            Trouble::Unknown(h) => write!(f, "{}: not supported yet", h.name()),
            Trouble::Unanswered => f.write_str("it did not answer as it should"),
            Trouble::Booting => f.write_str("it is still starting"),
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
    panel: Panel,
    /// Pictures without an answer, in a row.
    missed: u32,
}

impl<L: Link> Session<L> {
    /// Makes the handshake (the caller waited 50 ms after opening the screen, as TRCC does).
    /// An LY bar that doesn't answer is spoken to anyway, as InfoPanel does; the others are
    /// tried again later.
    pub fn start(mut link: L, wire: Wire) -> Result<Self, Trouble> {
        let h = handshake(wire);
        let mut reply = vec![0u8; wire.reply_len()];
        let n = link.exchange(Checked::new(wire, &h)?, &mut reply, wire.hello_ms())?;
        let said = hello(wire, &reply[..n.min(reply.len())]).unwrap_or(Hello {
            wire,
            ..Hello::default()
        });
        if said.booting {
            return Err(Trouble::Booting);
        }
        if wire != Wire::Ly && !(said.answered && said.proper) {
            return Err(Trouble::Unanswered);
        }
        let panel = said.panel().ok_or(Trouble::Unknown(said))?;
        Ok(Self {
            link,
            hello: said,
            panel,
            missed: 0,
        })
    }

    /// What the screen said of itself.
    pub fn said(&self) -> Hello {
        self.hello
    }

    /// What it is.
    pub fn panel(&self) -> Panel {
        self.panel
    }

    pub fn link(&mut self) -> &mut L {
        &mut self.link
    }

    /// Sends a picture; whether the screen answered (those that never answer: whether it was
    /// sent). After [`MISSES`] pictures in a row that it didn't, [`Trouble::Silent`]: the
    /// screen is to be closed and opened again. A picture not of its size is refused before
    /// anything is sent ([`Refused::Misfit`]).
    pub fn show(&mut self, p: &Picture) -> Result<bool, Trouble> {
        if !self.panel.fits(p) {
            return Err(Refused::Misfit.into());
        }
        let wire = self.hello.wire;
        let mut answer = vec![0u8; PACKET];
        match wire {
            Wire::Ly | Wire::Ly1 => {
                let buf = chunks_of(wire, &p.bytes)?;
                for w in writes(&buf) {
                    self.link.put(Checked::new(wire, w)?)?;
                }
            }
            Wire::Hid => {
                let buf = hid::frame(&self.panel, p)?;
                self.link.put(Checked::new(wire, &buf)?)?;
                // InfoPanel's pause after a picture: 1 ms, 20 ms after the many reports of
                // one of RGB565.
                let ms = if p.format == Format::Jpeg { 1 } else { 20 };
                std::thread::sleep(std::time::Duration::from_millis(ms));
                return Ok(true);
            }
            Wire::Ali => {
                let buf = ali::frame(&self.panel, p)?;
                self.link.put(Checked::new(wire, &buf)?)?;
                answer.truncate(ali::ACK);
            }
            Wire::Bulk => {
                let buf = bulk::frame(&self.panel, p)?;
                self.link.put(Checked::new(wire, &buf)?)?;
                // USBLCDNEW sleeps 15 ms after each picture; nothing is read back.
                std::thread::sleep(std::time::Duration::from_millis(15));
                return Ok(true);
            }
        }
        if self.link.get(&mut answer, ACK_MS)? > 0 {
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

/// An opaque BGRA picture as RGB565, the low bits dropped without dithering as TRCC's
/// `ImageTo565` does (InfoPanel: "exact match to TRCC FormCZTV.ImageTo565"); `big`: the high
/// byte first.
pub fn rgb565(bgra: &[u8], big: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len() / 2);
    for p in bgra.as_chunks::<4>().0 {
        let (b, g, r) = (p[0], p[1], p[2]);
        let hi = (r & 0xF8) | (g >> 5);
        let lo = ((g & 0x1C) << 3) | (b >> 3);
        out.extend_from_slice(&if big { [hi, lo] } else { [lo, hi] });
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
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
        let h = handshake(Wire::Ly);
        assert_eq!(h.len(), 2048);
        assert_eq!(&h[..9], &[0x02, 0xFF, 0, 0, 0, 0, 0, 0, 0x01]);
        assert!(h[9..].iter().all(|&b| b == 0));
        assert!(Checked::new(Wire::Ly, &h).is_ok_and(|c| c.is_hello()));
        // LY1's is 512 bytes, else the same; neither passes as the other's.
        let h1 = handshake(Wire::Ly1);
        assert_eq!((h1.len(), &h1[..9]), (512, &h[..9]));
        assert!(Checked::new(Wire::Ly1, &h1).is_ok());
        assert_eq!(check(Wire::Ly, &h1), Err(Refused::Length(512)));
        assert_eq!(check(Wire::Ly1, &h), Err(Refused::Length(2048)));
    }

    #[test]
    fn the_real_answer_is_read() {
        let h = hello(Wire::Ly, &real_reply()).unwrap();
        assert!(h.answered && h.proper);
        assert_eq!(h.id, u32::from_le_bytes([0xc5, 0xc4, 0x93, 0xe0]));
        assert_eq!((h.model, h.sub), (1, 3));
        assert_eq!(h.said, (1920, 480));
        assert_eq!(h.panel(), Some(Panel::BAR));
        assert!(h.panel().is_some_and(|p| !p.untested));
        assert_eq!((Panel::BAR.rows(true), Panel::BAR.rows(false)), (462, 480));
        assert_eq!(h.turn(), 0, "SUB 3: TRCC sends it as it is");
        // Short answers and odd ones are read as far as they go, and only noted.
        let short = hello(Wire::Ly, &real_reply()[..21]).unwrap();
        assert_eq!((short.model, short.sub, short.said), (1, 1, (0, 0)));
        let mut odd = real_reply();
        odd[8] = 3;
        let odd = hello(Wire::Ly, &odd).unwrap();
        assert!(odd.answered && !odd.proper && odd.panel().is_some());
        // No answer at all: the 9.16" bar, as it is.
        assert!(hello(Wire::Ly, &[]).is_none());
        let none = Hello::default();
        assert_eq!((none.panel(), none.turn()), (Some(Panel::BAR), 0));
    }

    #[test]
    fn models_and_the_turn() {
        let mut r = real_reply();
        for model in 0..=3 {
            r[20] = model;
            assert_eq!(
                hello(Wire::Ly, &r).unwrap().panel().unwrap().name,
                Panel::BAR.name
            );
        }
        // The 6.86" and the 11.3", and models nobody knows.
        r[20] = 4;
        let p = hello(Wire::Ly, &r).unwrap().panel().unwrap();
        assert_eq!(
            (p.width, p.height, p.has_short(), p.untested),
            (1280, 480, false, true)
        );
        r[20] = 5;
        let p = hello(Wire::Ly, &r).unwrap().panel().unwrap();
        assert_eq!((p.width, p.rows(false), p.rows(true)), (1920, 440, 400));
        assert!(p.untested);
        for model in [6, 7, 255] {
            r[20] = model;
            let h = hello(Wire::Ly, &r).unwrap();
            assert_eq!(h.panel(), None, "{model}");
            assert!(!h.name().is_empty());
        }
        r[20] = 1;
        for (b22, turn) in [(0, 180), (1, 0), (2, 0), (3, 0), (4, 180)] {
            r[22] = b22;
            assert_eq!(hello(Wire::Ly, &r).unwrap().turn(), turn, "SUB {}", b22 + 1);
        }
        // Built in standing (SUB 6 and more on the bar): a quarter more.
        r[22] = 5;
        assert_eq!(hello(Wire::Ly, &r).unwrap().turn(), 90);
        r[22] = 255;
        assert_eq!(hello(Wire::Ly, &r).unwrap().sub, 0);
        // The 6.86" at SUB 2 is sent standing: its pictures are 480 x 1280.
        (r[20], r[22]) = (4, 1);
        let h = hello(Wire::Ly, &r).unwrap();
        let p = h.panel().unwrap();
        assert_eq!(
            (h.turn(), p.wire(true), p.named((480, 1280))),
            (90, (480, 1280), (1280, 480))
        );
    }

    #[test]
    fn turns_by_the_table() {
        let j = Format::Jpeg;
        let le = Format::Rgb565 { big: false };
        assert_eq!(base_turn(480, 480, j, 0), 0);
        assert_eq!(base_turn(1600, 720, j, 1), 180);
        assert_eq!(base_turn(1600, 720, j, 3), 0);
        assert_eq!(base_turn(960, 320, j, 4), 0);
        assert_eq!(base_turn(960, 320, j, 5), 180);
        assert_eq!(base_turn(960, 540, j, 7), 180);
        assert_eq!(base_turn(320, 240, le, 0), 90);
        assert_eq!(base_turn(320, 240, j, 0), 0);
        assert_eq!(base_turn(640, 172, le, 0), 270);
        assert_eq!(base_turn(640, 172, le, 5), 90);
        assert_eq!(base_turn(240, 240, le, 9), 0);
    }

    #[test]
    fn acks() {
        assert!(is_ack(&real_reply()));
        assert!(is_ack(&[3, 0xFF, 0, 0, 0, 0, 0, 0, 1]));
        assert!(!is_ack(&[3, 0xFF, 0, 0, 0, 0, 0, 0]));
        assert!(!is_ack(&[3, 0xFF, 0, 0, 0, 0, 0, 0, 3]));
        assert!(!is_ack(&[]));
    }

    pub(crate) fn jpeg(n: usize) -> Vec<u8> {
        let mut j: Vec<u8> = (0..n).map(|i| (i % 251) as u8 | 1).collect();
        if n >= 2 {
            (j[0], j[1]) = (0xFF, 0xD8);
        }
        j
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
        // LY1: command 2, no empty chunk.
        let one = chunks_of(Wire::Ly1, &j).unwrap();
        assert_eq!(one.len(), 3 * PACKET);
        assert!(one.chunks(PACKET).all(|c| c[8] == 2));
        assert_eq!(check(Wire::Ly1, &one), Ok(false));
        assert_eq!(check(Wire::Ly, &one), Err(Refused::Command(2)));
        assert_eq!(check(Wire::Ly1, &buf), Err(Refused::Command(1)));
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
                assert_eq!(check(Wire::Ly, w), Ok(false), "{len}");
            }
            let one = chunks_of(Wire::Ly1, &jpeg(len)).unwrap();
            assert_eq!(one.len(), real * PACKET, "LY1 {len}");
            for w in writes(&one) {
                assert_eq!(check(Wire::Ly1, w), Ok(false), "LY1 {len}");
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
        for wire in [Wire::Ly, Wire::Ly1] {
            let ok = chunk_command(wire);
            // The firmware's update: a chunk with command 3, and the handshake that asks for it.
            let mut ota = chunks_of(wire, &jpeg(1000)).unwrap();
            ota[8] = 3;
            assert_eq!(check(wire, &ota[..1536]), Err(Refused::Command(3)));
            let mut ask = handshake(wire);
            ask[8] = 3;
            assert_eq!(check(wire, &ask), Err(Refused::Command(3)));
            // Every command but the picture's, in either kind.
            for cmd in 0..=255u8 {
                let mut h = handshake(wire);
                h[8] = cmd;
                assert_eq!(Checked::new(wire, &h).is_ok(), cmd == 1, "{wire:?} {cmd}");
                let mut c = chunks_of(wire, &jpeg(600)).unwrap();
                c[8] = cmd;
                assert_eq!(Checked::new(wire, &c).is_ok(), cmd == ok, "{wire:?} {cmd}");
                // In a later chunk of the same write.
                let mut c = chunks_of(wire, &jpeg(600)).unwrap();
                c[PACKET + 8] = cmd;
                assert_eq!(Checked::new(wire, &c).is_ok(), cmd == ok, "later {cmd}");
            }
            // Other kinds, and first bytes that differ.
            for (a, b) in [
                (0x01, 0xFE),
                (0x02, 0x00),
                (0x03, 0xFF),
                (0xFF, 0x01),
                (0, 0),
            ] {
                let mut h = handshake(wire);
                (h[0], h[1]) = (a, b);
                assert!(Checked::new(wire, &h).is_err(), "{a:02x} {b:02x}");
                let mut c = chunks_of(wire, &jpeg(600)).unwrap();
                (c[PACKET], c[PACKET + 1]) = (a, b);
                assert!(Checked::new(wire, &c).is_err(), "later {a:02x} {b:02x}");
            }
            // A handshake with anything else in it, or of another length.
            let mut h = handshake(wire);
            h[100] = 1;
            assert_eq!(check(wire, &h), Err(Refused::Header));
            let mut long = handshake(wire);
            long.push(0);
            assert!(matches!(check(wire, &long), Err(Refused::Length(_))));
            assert!(matches!(check(wire, &h[..300]), Err(Refused::Length(_))));
            // Chunks: too much at once, not whole packets, nonsense counts.
            let buf = chunks_of(wire, &jpeg(20 * 496)).unwrap();
            assert_eq!(check(wire, &buf[..8192]), Err(Refused::Length(8192)));
            assert_eq!(check(wire, &buf[..600]), Err(Refused::Length(600)));
            let mut c = chunks_of(wire, &jpeg(600)).unwrap();
            c[11] = 9; // index past the count
            assert_eq!(check(wire, &c), Err(Refused::Header));
            let mut c = chunks_of(wire, &jpeg(600)).unwrap();
            c[14] = 1;
            assert_eq!(check(wire, &c), Err(Refused::Header));
            let mut c = chunks_of(wire, &jpeg(600)).unwrap();
            c[4] = 1; // a total the count does not fit
            assert_eq!(check(wire, &c), Err(Refused::Header));
            let mut c = chunks_of(wire, &jpeg(600)).unwrap();
            c[PACKET + HEADER + 200] = 7; // past the data of the last chunk
            assert_eq!(check(wire, &c), Err(Refused::Header));
            assert_eq!(check(wire, &[0; 2048]), Err(Refused::Command(0)));
            assert_eq!(check(wire, &[1, 0xFF]), Err(Refused::Length(2)));
            assert_eq!(check(wire, &[]), Err(Refused::Length(0)));
        }
        // Empty chunks first, and LY1 never has any.
        let mut c = chunks(&jpeg(600)).unwrap();
        c.copy_within(0..PACKET, 2 * PACKET);
        c[..PACKET].fill(0);
        assert!(check(Wire::Ly, &c).is_err());
        let mut c = chunks(&jpeg(600)).unwrap();
        c[PACKET..2 * PACKET].fill(0);
        c.copy_within(0..PACKET, 2 * PACKET);
        assert_eq!(check(Wire::Ly, &c), Err(Refused::Order));
        let mut c = chunks_of(Wire::Ly1, &jpeg(600)).unwrap();
        c.extend([0; PACKET]);
        assert_eq!(check(Wire::Ly1, &c), Err(Refused::Command(0)));
        // A buffer of one protocol is no packet of the others.
        for other in [Wire::Hid, Wire::Ali, Wire::Bulk] {
            assert!(check(other, &handshake(Wire::Ly)).is_err(), "{other:?}");
            assert!(
                check(other, &chunks(&jpeg(600)).unwrap()).is_err(),
                "{other:?}"
            );
        }
    }

    /// A screen in memory: answers as told, and keeps what it was sent.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub sent: Vec<Vec<u8>>,
        /// What it answers, in turn; when none are left, nothing.
        pub answers: std::collections::VecDeque<Vec<u8>>,
        pub gone: bool,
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

    /// A JPEG picture of the bar's.
    fn bar(n: usize) -> Picture {
        Picture {
            width: 1920,
            height: 462,
            format: Format::Jpeg,
            bytes: jpeg(n),
        }
    }

    #[test]
    fn a_session_greets_shows_and_gives_up() {
        let mut fake = Fake::default();
        fake.answers.push_back(real_reply());
        fake.answers.push_back(ack());
        let mut s = Session::start(fake, Wire::Ly).unwrap();
        assert_eq!(s.said().model, 1);
        assert!(s.show(&bar(5000)).unwrap());
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake(Wire::Ly));
        // 5000 bytes: 11 chunks, 12 with padding: one write of 4096, one of 2048.
        assert_eq!(
            sent[1..].iter().map(Vec::len).collect::<Vec<_>>(),
            [4096, 2048]
        );
        // An answer in between counts the misses from nothing again.
        for _ in 0..MISSES - 1 {
            assert!(!s.show(&bar(100)).unwrap());
        }
        s.link().answers.push_back(vec![9]); // any answer counts, as in InfoPanel
        assert!(s.show(&bar(100)).unwrap());
        // Then five without: the screen is to be opened again.
        for _ in 0..MISSES - 1 {
            assert!(!s.show(&bar(100)).unwrap());
        }
        assert!(matches!(s.show(&bar(100)), Err(Trouble::Silent)));
    }

    #[test]
    fn a_session_with_a_quiet_or_odd_screen() {
        // No answer to the handshake: it goes on, taking the 9.16" bar.
        let mut s = Session::start(Fake::default(), Wire::Ly).unwrap();
        assert!(!s.said().answered);
        assert_eq!(s.said().panel(), Some(Panel::BAR));
        assert_eq!(s.link().sent.len(), 1);
        // A picture that may not go is refused before anything is sent.
        let mut empty = bar(0);
        empty.bytes.clear();
        assert!(matches!(s.show(&empty), Err(Trouble::Refused(_))));
        // Nor one of another size, or kind.
        let mut wrong = bar(100);
        wrong.height = 500;
        assert!(matches!(
            s.show(&wrong),
            Err(Trouble::Refused(Refused::Misfit))
        ));
        let mut wrong = bar(100);
        wrong.format = Format::Rgb565 { big: false };
        assert!(matches!(
            s.show(&wrong),
            Err(Trouble::Refused(Refused::Misfit))
        ));
        assert_eq!(s.link().sent.len(), 1);
        // 480 rows fit too.
        let mut tall = bar(100);
        tall.height = 480;
        assert!(s.show(&tall).is_ok());
        // Unplugged.
        s.link().gone = true;
        assert!(matches!(s.show(&bar(100)), Err(Trouble::Link(_))));
        // Another model: only the handshake was sent.
        let mut r = real_reply();
        r[20] = 9;
        let mut fake = Fake::default();
        fake.answers.push_back(r);
        assert!(matches!(
            Session::start(fake, Wire::Ly),
            Err(Trouble::Unknown(_))
        ));
        // Gone before the handshake.
        let fake = Fake {
            gone: true,
            ..Default::default()
        };
        assert!(matches!(
            Session::start(fake, Wire::Ly),
            Err(Trouble::Link(_))
        ));
    }

    /// LY1's answer: 9.16" (PM 49 + 16 = 65), the width InfoPanel reads, SUB 3.
    fn ly1_reply() -> Vec<u8> {
        let mut r = vec![0u8; 511];
        (r[0], r[1], r[8], r[20], r[22]) = (3, 0xFF, 1, 16, 3);
        r[24..28].copy_from_slice(&1920u32.to_le_bytes());
        r[28..32].copy_from_slice(&480u32.to_le_bytes());
        r
    }

    #[test]
    fn ly1_models_are_those_both_sources_agree_on() {
        let h = hello(Wire::Ly1, &ly1_reply()).unwrap();
        let p = h.panel().unwrap();
        assert_eq!(
            (p.width, p.height, p.untested, h.turn()),
            (1920, 462, true, 0)
        );
        // A width that is not the panel's, an unknown PM, an improper answer: not drawn for.
        let mut r = ly1_reply();
        r[24..28].copy_from_slice(&1280u32.to_le_bytes());
        assert_eq!(hello(Wire::Ly1, &r).unwrap().panel(), None);
        let mut r = ly1_reply();
        r[20] = 1;
        assert_eq!(hello(Wire::Ly1, &r).unwrap().panel(), None);
        let mut r = ly1_reply();
        r[20] = 250; // PM past 255
        assert_eq!(hello(Wire::Ly1, &r).unwrap().panel(), None);
        let mut r = ly1_reply();
        r[8] = 3;
        assert_eq!(hello(Wire::Ly1, &r).unwrap().panel(), None);
        // 1280 x 480.
        let mut r = ly1_reply();
        r[20] = 19;
        r[24..28].copy_from_slice(&1280u32.to_le_bytes());
        assert_eq!(hello(Wire::Ly1, &r).unwrap().panel().unwrap().width, 1280);
    }

    #[test]
    fn an_ly1_session() {
        let mut fake = Fake::default();
        fake.answers.push_back(ly1_reply());
        fake.answers.push_back(ack());
        let mut s = Session::start(fake, Wire::Ly1).unwrap();
        assert_eq!(s.panel().wire(true), (1920, 462));
        assert!(s.show(&bar(5000)).unwrap());
        let sent = &s.link().sent;
        assert_eq!(sent[0], handshake(Wire::Ly1));
        // 11 chunks, no padding: 4096 and 1536.
        assert_eq!(
            sent[1..].iter().map(Vec::len).collect::<Vec<_>>(),
            [4096, 1536]
        );
        // No answer, or an odd one: tried again later, nothing more sent.
        let fake = Fake::default();
        assert!(matches!(
            Session::start(fake, Wire::Ly1),
            Err(Trouble::Unanswered)
        ));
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

    #[test]
    fn rgb565_as_trcc_makes_it() {
        // Pure red, green, blue and white, BGRA.
        let px = [
            0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255,
        ];
        assert_eq!(
            rgb565(&px, true),
            [0xF8, 0x00, 0x07, 0xE0, 0x00, 0x1F, 0xFF, 0xFF]
        );
        assert_eq!(
            rgb565(&px, false),
            [0x00, 0xF8, 0xE0, 0x07, 0x1F, 0x00, 0xFF, 0xFF]
        );
    }
}
