//! The lighting chip of ASUS's graphics cards, made by ENE ("Aura"): what is said to it, over
//! any [`Bus`]. No bus is touched here; the tests talk to a made-up chip.
//!
//! The chip has registers with 16-bit numbers. Command 0 chooses one (the number's high byte
//! first); then 0x81 reads the byte in it, 1 writes one, and 3 writes several from there on,
//! their number first. The facts (none of the code) are from OpenRGB
//! (`Controllers/ENESMBusController`, under the GPL) and, for graphics cards in particular,
//! SignalRGB's public plugin (`Plugins/Asus/GPUs/Asus_Ampere_Lovelace_GPU.js` in
//! <https://gitlab.com/signalrgb/signal-plugins>), which agree on all that is used here:
//!
//! | Register | What it is |
//! |---|---|
//! | 0x1000 | the chip's name, 15 letters |
//! | 0x1C03 | how many lights it has (on graphics cards) |
//! | 0x8020 | 1: shows the colors it is sent; 0: its own effect |
//! | 0x80A0 | 1: do what 0x8020 says now |
//! | 0x8100 | the colors: red, **blue**, green of one light after the other |
//!
//! 0xAA in 0x80A0 would save what is shown in the chip's flash, which wears out: [`Chip`] can't
//! say that, see [`Order`].

use std::fmt;

use super::Result;
use crate::Rgb;

/// How the chip is reached.
pub trait Bus {
    fn read(&mut self, command: u8) -> Result<u8>;
    /// At most 16 bytes.
    fn write(&mut self, command: u8, data: &[u8]) -> Result<()>;
}

impl Bus for crow_win32::cardlights::CardLights {
    fn read(&mut self, command: u8) -> Result<u8> {
        self.read(command)
    }

    fn write(&mut self, command: u8, data: &[u8]) -> Result<()> {
        self.write(command, data)
    }
}

const CHOOSE: u8 = 0x00;
const WRITE: u8 = 0x01;
const WRITE_BLOCK: u8 = 0x03;
const READ: u8 = 0x81;
/// Reading these 16 gives 0 to 15 on every chip of this sort: OpenRGB recognizes them by it.
const COUNTING: u8 = 0xA0;

const NAME: u16 = 0x1000;
const NAME_LEN: u16 = 15;
const LIGHTS: u16 = 0x1C03;
const DIRECT: u16 = 0x8020;
const APPLY: u16 = 0x80A0;
const COLORS: u16 = 0x8100;

/// The chips on graphics cards that take colors at [`COLORS`] and have their lights counted in
/// [`LIGHTS`] (OpenRGB: found on the RTX 30 and 40 series; 1110 on a Strix 4080, 1111 on a
/// Strix 4090, 1107 on a TUF 4070 Ti, 0008 on a Strix 4070 Super). Others are left alone.
const NAMES: [&str; 5] = [
    "AUMA0-E6K5-0107",
    "AUMA0-E6K5-1107",
    "AUMA0-E6K5-1110",
    "AUMA0-E6K5-1111",
    "AUMA0-E6K5-0008",
];

/// More lights than this would write past the colors (SignalRGB's limit too).
pub const MOST: usize = 30;
/// Bytes of colors in one block: with their number, no more than the driver takes.
const BLOCK: usize = 15;

/// All that is ever written to a register of the chip.
enum Order<'a> {
    /// Show what is sent, or the chip's own effect.
    Direct(bool),
    Apply,
    /// From which byte on, and the bytes (at most [`BLOCK`]).
    Colors(usize, &'a [u8]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It is not the chip it should be: leave it alone.
    NotIt(String),
    /// The way to it doesn't work (now).
    Bus(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::NotIt(s) | Trouble::Bus(s) => f.write_str(s),
        }
    }
}

/// A chip that was recognized.
pub struct Chip<B> {
    bus: B,
    name: String,
    lights: usize,
    /// It shows what is sent.
    taken: bool,
    /// The color bytes it has.
    shown: Vec<u8>,
}

impl<B: Bus> Chip<B> {
    /// Makes sure it is a chip that is known, and only asks to find out: the reads that
    /// recognize it come first, and nothing is chosen on one that fails them.
    pub fn recognize(mut bus: B) -> std::result::Result<Self, Trouble> {
        for n in 0..16 {
            let got = bus.read(COUNTING + n).map_err(Trouble::Bus)?;
            if got != n {
                return Err(Trouble::NotIt(
                    "what answers isn't the lighting chip that should be there".into(),
                ));
            }
        }
        let mut chip = Self {
            bus,
            name: String::new(),
            lights: 0,
            taken: false,
            shown: Vec::new(),
        };
        for n in 0..NAME_LEN {
            let c = chip.ask(NAME + n).map_err(Trouble::Bus)?;
            // As much of a strange name as can be shown.
            chip.name
                .push(if c.is_ascii_graphic() { c.into() } else { '?' });
        }
        if !NAMES.contains(&chip.name.as_str()) {
            return Err(Trouble::NotIt(format!(
                "its lighting chip, {}, is one that isn't known",
                chip.name
            )));
        }
        chip.lights = chip.ask(LIGHTS).map_err(Trouble::Bus)?.into();
        if !(1..=MOST).contains(&chip.lights) {
            return Err(Trouble::NotIt(format!(
                "its lighting chip says it has {} lights, which can't be",
                chip.lights
            )));
        }
        Ok(chip)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn lights(&self) -> usize {
        self.lights
    }

    /// One color for each light. What the chip has already is not sent again.
    pub fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        if colors.is_empty() {
            return Ok(());
        }
        let bytes = self.bytes(colors);
        if !self.taken {
            self.shown.clear();
            self.order(Order::Direct(true))?;
            self.order(Order::Apply)?;
            self.taken = true;
        }
        let had = std::mem::take(&mut self.shown);
        for (i, part) in bytes.chunks(BLOCK).enumerate() {
            let at = i * BLOCK;
            if had.get(at..at + part.len()) != Some(part) {
                self.order(Order::Colors(at, part))?;
            }
        }
        self.shown = bytes;
        Ok(())
    }

    /// Back to the chip's own effect.
    pub fn release(&mut self) -> Result<()> {
        if !self.taken {
            return Ok(());
        }
        self.taken = false;
        self.shown.clear();
        self.order(Order::Direct(false))?;
        self.order(Order::Apply)
    }

    /// The colors in the chip's order, for exactly its lights.
    fn bytes(&self, colors: &[Rgb]) -> Vec<u8> {
        (0..self.lights)
            .flat_map(|i| {
                let Rgb(r, g, b) = colors[i * colors.len() / self.lights];
                [r, b, g]
            })
            .collect()
    }

    fn choose(&mut self, register: u16) -> Result<()> {
        self.bus.write(CHOOSE, &register.to_be_bytes())
    }

    fn ask(&mut self, register: u16) -> Result<u8> {
        self.choose(register)?;
        self.bus.read(READ)
    }

    /// Nothing is written when the register could not be chosen: it would go to another one.
    fn order(&mut self, o: Order<'_>) -> Result<()> {
        match o {
            Order::Direct(on) => {
                self.choose(DIRECT)?;
                self.bus.write(WRITE, &[on.into()])
            }
            Order::Apply => {
                self.choose(APPLY)?;
                self.bus.write(WRITE, &[1])
            }
            Order::Colors(at, part) => {
                let part = &part[..part.len().min(BLOCK)];
                if at + part.len() > MOST * 3 {
                    return Err("more lights than there can be".into());
                }
                self.choose(COLORS + at as u16)?;
                let mut block = vec![part.len() as u8];
                block.extend_from_slice(part);
                self.bus.write(WRITE_BLOCK, &block)
            }
        }
    }
}

/// A made-up chip.
#[cfg(test)]
pub(super) mod fake {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    #[derive(Default)]
    pub struct Inside {
        pub registers: HashMap<u16, u8>,
        chosen: u16,
        /// It counts from 0 to 15, as it should.
        pub counts: bool,
        pub writes: Vec<(u8, Vec<u8>)>,
        pub reads: usize,
        /// This many more transfers work; `None`: all do.
        pub works_for: Option<usize>,
    }

    #[derive(Clone, Default)]
    pub struct Fake(pub Rc<RefCell<Inside>>);

    impl Fake {
        pub fn new(name: &str, lights: u8) -> Self {
            let f = Self::default();
            let mut i = f.0.borrow_mut();
            i.counts = true;
            for (n, c) in name.bytes().enumerate() {
                i.registers.insert(NAME + n as u16, c);
            }
            i.registers.insert(LIGHTS, lights);
            drop(i);
            f
        }

        pub fn register(&self, r: u16) -> Option<u8> {
            self.0.borrow().registers.get(&r).copied()
        }

        /// What was written to registers, as (register, byte).
        pub fn written(&self) -> Vec<(u16, u8)> {
            let mut at = 0u16;
            let mut out = Vec::new();
            for (command, data) in &self.0.borrow().writes {
                match *command {
                    CHOOSE => at = u16::from_be_bytes([data[0], data[1]]),
                    WRITE => out.push((at, data[0])),
                    _ => out.extend(data[1..].iter().zip(at..).map(|(b, r)| (r, *b))),
                }
            }
            out
        }

        fn transfer(&self) -> Result<()> {
            if let Some(n) = &mut self.0.borrow_mut().works_for {
                *n = n.checked_sub(1).ok_or("nothing answers")?;
            }
            Ok(())
        }
    }

    impl Bus for Fake {
        fn read(&mut self, command: u8) -> Result<u8> {
            self.transfer()?;
            let mut i = self.0.borrow_mut();
            i.reads += 1;
            Ok(match command {
                READ => i.registers.get(&i.chosen).copied().unwrap_or(0xFF),
                c if c >= COUNTING && i.counts => c - COUNTING,
                _ => 0xFF,
            })
        }

        fn write(&mut self, command: u8, data: &[u8]) -> Result<()> {
            assert!((1..=16).contains(&data.len()));
            self.transfer()?;
            let mut i = self.0.borrow_mut();
            i.writes.push((command, data.to_vec()));
            let at = i.chosen;
            match command {
                CHOOSE => i.chosen = u16::from_be_bytes([data[0], data[1]]),
                WRITE => _ = i.registers.insert(at, data[0]),
                WRITE_BLOCK => {
                    assert_eq!(usize::from(data[0]), data.len() - 1);
                    for (b, r) in data[1..].iter().zip(at..) {
                        i.registers.insert(r, *b);
                    }
                }
                _ => panic!("no such command"),
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;

    const STRIX: &str = "AUMA0-E6K5-0107";

    fn refused(f: &Fake) -> String {
        match Chip::recognize(f.clone()) {
            Err(Trouble::NotIt(why)) => why,
            Err(Trouble::Bus(why)) => panic!("{why}"),
            Ok(_) => panic!("recognized"),
        }
    }

    #[test]
    fn a_known_chip_is_recognized() {
        for name in NAMES {
            let f = Fake::new(name, 22);
            let chip = Chip::recognize(f.clone()).ok().unwrap();
            assert_eq!((chip.name(), chip.lights()), (name, 22));
            // Nothing but choosing what to read.
            assert_eq!(f.written(), []);
            assert!(f.0.borrow().writes.iter().all(|(c, _)| *c == CHOOSE));
        }
    }

    #[test]
    fn others_are_left_alone() {
        // Not a chip of this sort at all: not even a register is chosen.
        let f = Fake::new(STRIX, 22);
        f.0.borrow_mut().counts = false;
        assert!(refused(&f).contains("isn't the lighting chip"));
        assert!(f.0.borrow().writes.is_empty());
        assert_eq!(f.0.borrow().reads, 1);
        // One for motherboards, one that isn't known yet, a name cut short.
        for name in ["AUMA0-E6K5-0106", "AUMA0-E6K5-9999", "AUMA0-E6K5", ""] {
            let f = Fake::new(name, 22);
            assert!(refused(&f).contains("isn't known"), "{name}");
            assert_eq!(f.written(), []);
        }
        // Lights that can't be.
        for n in [0, 31, 255] {
            assert!(refused(&Fake::new(STRIX, n)).contains("can't be"));
        }
    }

    #[test]
    fn colors_are_sent() {
        let f = Fake::new(STRIX, 22);
        let mut chip = Chip::recognize(f.clone()).ok().unwrap();
        let colors: Vec<Rgb> = (0..22).map(|i| Rgb(i, 100 + i, 200 + i)).collect();
        chip.show(&colors).unwrap();
        assert_eq!(f.register(DIRECT), Some(1));
        assert_eq!(f.register(APPLY), Some(1));
        for i in 0..22u8 {
            let at = COLORS + u16::from(i) * 3;
            // Red, blue, green.
            let got = [0, 1, 2].map(|n| f.register(at + n).unwrap());
            assert_eq!(got, [i, 200 + i, 100 + i]);
        }
        // Taken over first, and nothing beyond the last light.
        assert_eq!(f.written()[..2], [(DIRECT, 1), (APPLY, 1)]);
        assert_eq!(f.written().len(), 2 + 66);
        assert_eq!(f.register(COLORS + 66), None);
    }

    #[test]
    fn only_what_changed_is_sent() {
        let f = Fake::new(STRIX, 22);
        let mut chip = Chip::recognize(f.clone()).ok().unwrap();
        let mut colors = vec![Rgb(1, 2, 3); 22];
        chip.show(&colors).unwrap();
        let n = f.0.borrow().writes.len();
        chip.show(&colors).unwrap();
        assert_eq!(f.0.borrow().writes.len(), n);
        colors[21] = Rgb(9, 9, 9);
        chip.show(&colors).unwrap();
        // The last block: choose, write.
        assert_eq!(f.0.borrow().writes.len(), n + 2);
        assert_eq!(f.register(COLORS + 63), Some(9));
    }

    #[test]
    fn any_number_of_colors_fits() {
        let f = Fake::new(STRIX, 4);
        let mut chip = Chip::recognize(f.clone()).ok().unwrap();
        chip.show(&[]).unwrap();
        assert_eq!(f.written(), []);
        chip.show(&[Rgb(7, 8, 9)]).unwrap();
        assert_eq!(f.register(COLORS + 9), Some(7));
        let many: Vec<Rgb> = (0..40).map(|i| Rgb(i, i, i)).collect();
        chip.show(&many).unwrap();
        assert_eq!(f.register(COLORS + 9), Some(30));
        assert_eq!(f.register(COLORS + 12), None);
    }

    #[test]
    fn the_chips_own_effect_comes_back() {
        let f = Fake::new(STRIX, 22);
        let mut chip = Chip::recognize(f.clone()).ok().unwrap();
        chip.release().unwrap();
        assert_eq!(f.written(), []); // it wasn't ours
        chip.show(&[Rgb(1, 2, 3)]).unwrap();
        chip.release().unwrap();
        assert_eq!(f.register(DIRECT), Some(0));
        let n = f.0.borrow().writes.len();
        // Taking it again sends everything again.
        chip.show(&[Rgb(1, 2, 3)]).unwrap();
        assert_eq!(f.register(DIRECT), Some(1));
        assert_eq!(f.0.borrow().writes.len(), n + 4 + 10);
    }

    #[test]
    fn nothing_is_ever_saved_in_the_chip() {
        let f = Fake::new(STRIX, 30);
        let mut chip = Chip::recognize(f.clone()).ok().unwrap();
        for v in 0..=255 {
            chip.show(&[Rgb(v, 0xAA, v)]).unwrap();
        }
        chip.release().unwrap();
        for (register, v) in f.written() {
            match register {
                DIRECT => assert!(v < 2),
                APPLY => assert_eq!(v, 1),
                r => assert!((COLORS..COLORS + 90).contains(&r), "{r:#x}"),
            }
        }
    }

    #[test]
    fn a_register_that_is_not_chosen_is_not_written() {
        let f = Fake::new(STRIX, 22);
        let mut chip = Chip::recognize(f.clone()).ok().unwrap();
        f.0.borrow_mut().works_for = Some(0);
        assert!(chip.show(&[Rgb(1, 2, 3)]).is_err());
        assert_eq!(f.written(), []);
        // It breaks between two blocks: all are sent again once it works.
        f.0.borrow_mut().works_for = Some(6);
        assert!(chip.show(&[Rgb(1, 2, 3)]).is_err());
        f.0.borrow_mut().works_for = None;
        let n = f.written().len();
        chip.show(&[Rgb(1, 2, 3)]).unwrap();
        assert_eq!(f.written().len(), n + 66);
    }
}
