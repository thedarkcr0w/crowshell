//! Case and processor fans on Gigabyte's boards: their ITE Super I/O chip, reached through the
//! board's own firmware ([`crow_win32::gigabyte`]), which needs nothing installed, or through
//! PawnIO's `LpcIO` module, if the user has installed that driver. Nothing is tried on boards
//! of other makers, whose chips are different ones.
//!
//! What the registers mean is public:
//! - the kernel's `it87` documentation, <https://docs.kernel.org/hwmon/it87.html>: tachometers
//!   count 1.35 MHz pulses, PWM is set by hand or left to the chip's "Smart Guardian"
//! - the chip's logical device 4 is its environment controller, at the address in 0x60; its
//!   registers are read through that address + 5 (index) and + 6 (data)
//! - ITE's data sheets: 0x0C has 16-bit tachometers on, 0x13 has fans 1 to 3 in PWM mode, bit 7
//!   of a fan's PWM register leaves it to the chip, and its duty register (0x63...) is the
//!   speed out of 255
//! - which header of which board is which number, from what LibreHardwareMonitor's users
//!   found out
//!
//! Gigabyte's boards with two chips have a controller in the second one that drives its fans
//! itself and overrules what is set from outside. It is found by the chip's logical device 15
//! being on, and then its switch (0x947 of the chip's own memory) is reached only through the
//! PC's memory, where that device says (with its registers 0xF5, 0xF6 and 0xFC): the ports
//! 0x3F0 and 0x3F4 that other programs use instead are there on boards with an IT8792E whose
//! device 15 is off. Writing memory is nothing this program does, so those fans are only
//! read. Two sources agree:
//! - LibreHardwareMonitor: `FindGigabyteEC` in `LpcIO.cs` asks for the ports only on an
//!   IT8792E, and goes by memory when device 15 is on, as it is on X870E boards,
//!   <https://github.com/LibreHardwareMonitor/LibreHardwareMonitor>
//! - the kernel's `it87` as Frank Crawford keeps it: `FEAT_ECIO_H2RAM` is the IT8792E's only,
//!   the IT87952E has `FEAT_MMIO_H2RAM`, <https://github.com/frankcrawford/it87>

use crow_win32::gigabyte;
use crow_win32::hw::smbios;
use crow_win32::pawnio::{self, IsaBus, Module};

use super::{Backend, Result, Wanted, limit_of};
use crate::{Can, FLOOR, Fan, Need, Now, Reading, Temp, floor_of, plausible};

/// How long the chip is waited for while another program has it.
const TURN: u32 = 500;

/// How often the keeper's reading also looks whether the fans are still set by hand: every so
/// many times. Nobody but the BIOS after a sleep, or another program, changes that.
const CHECK: u32 = 5;

/// The ports of a Super I/O chip, as `LpcIO` gives them: one of two slots.
pub trait Ports {
    fn port_in(&mut self, port: u16) -> Result<u8>;
    fn port_out(&mut self, port: u16, v: u8) -> Result<()>;
    fn config_in(&mut self, reg: u8) -> Result<u8>;
    fn config_out(&mut self, reg: u8, v: u8) -> Result<()>;
    /// Has the module look where the chip's parts are, so that their ports can be used.
    fn find_parts(&mut self) -> Result<()>;
}

/// One of the two slots, through the driver.
pub struct Driver(Module);

impl Driver {
    fn open(code: &[u8], slot: u64) -> crow_win32::Result<Self> {
        let m = Module::load(code)?;
        m.run("ioctl_select_slot\0", &[slot], &mut [])?;
        Ok(Self(m))
    }

    fn one(&self, name: &'static str, input: &[u64]) -> Result<u64> {
        let mut out = [0];
        match self.0.run(name, input, &mut out) {
            Ok(1) => Ok(out[0]),
            Ok(_) => Err("the chip doesn't answer".into()),
            Err(e) => Err(e.message()),
        }
    }

    fn none(&self, name: &'static str, input: &[u64]) -> Result<()> {
        let r = self.0.run(name, input, &mut []);
        r.map(drop).map_err(|e| e.message())
    }
}

impl Ports for Driver {
    fn port_in(&mut self, port: u16) -> Result<u8> {
        let v = self.one("ioctl_pio_inb\0", &[u64::from(port)])?;
        Ok(v as u8)
    }

    fn port_out(&mut self, port: u16, v: u8) -> Result<()> {
        self.none("ioctl_pio_outb\0", &[u64::from(port), u64::from(v)])
    }

    fn config_in(&mut self, reg: u8) -> Result<u8> {
        let v = self.one("ioctl_superio_inb\0", &[u64::from(reg)])?;
        Ok(v as u8)
    }

    fn config_out(&mut self, reg: u8, v: u8) -> Result<()> {
        self.none("ioctl_superio_outb\0", &[u64::from(reg), u64::from(v)])
    }

    fn find_parts(&mut self) -> Result<()> {
        self.none("ioctl_find_bars\0", &[])
    }
}

/// One of the two slots, through the board's firmware.
pub struct Firmware(gigabyte::Ports);

/// The registers that fans are set with: the only ones that may be written.
const SETTING: [u8; 13] = [
    0x13, 0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF, 0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB,
];

impl Firmware {
    fn open(slot: u64) -> crow_win32::Result<Self> {
        let config = if slot == 0 { 0x2E } else { 0x4E };
        gigabyte::Ports::open(config, &SETTING).map(Self)
    }
}

impl Ports for Firmware {
    fn port_in(&mut self, port: u16) -> Result<u8> {
        self.0.port_in(port).map_err(|e| e.message())
    }

    fn port_out(&mut self, port: u16, v: u8) -> Result<()> {
        self.0.port_out(port, v).map_err(|e| e.message())
    }

    fn config_in(&mut self, reg: u8) -> Result<u8> {
        self.0.config_in(reg).map_err(|e| e.message())
    }

    fn config_out(&mut self, reg: u8, v: u8) -> Result<()> {
        self.0.config_out(reg, v).map_err(|e| e.message())
    }

    fn find_parts(&mut self) -> Result<()> {
        self.0.find_parts().map_err(|e| e.message())
    }
}

/// The chips that are known well enough: id, name, fans, temperatures.
const CHIPS: [(u16, &str, usize, usize); 4] = [
    (0x8689, "IT8689E", 6, 6),
    (0x8696, "IT8696E", 6, 6),
    (0x8733, "IT8792E", 3, 3),
    (0x8695, "IT87952E", 3, 3),
];

/// A chip that was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    id: u16,
    name: &'static str,
    fans: usize,
    temps: usize,
    /// Where its environment controller is.
    base: u16,
    /// Gigabyte's own controller runs in it.
    ruled: bool,
}

// Configuration registers.
const CONFIG_DEVICE: u8 = 0x07;
const CONFIG_ID: u8 = 0x20;
const CONFIG_ON: u8 = 0x30;
const CONFIG_BASE: u8 = 0x60;
const DEVICE_ENVIRONMENT: u8 = 0x04;
const DEVICE_CONTROLLER: u8 = 0x0F;

// The environment controller's.
const CONFIGURATION: u8 = 0x00;
const BANK: u8 = 0x06;
const TACHOMETERS: u8 = 0x0C;
const MAIN: u8 = 0x13;
const VENDOR: u8 = 0x58;
const TACHOMETER: [(u8, u8); 6] = [
    (0x0D, 0x18),
    (0x0E, 0x19),
    (0x0F, 0x1A),
    (0x80, 0x81),
    (0x82, 0x83),
    (0x4C, 0x4D),
];
/// Bit of [`TACHOMETERS`] of fans 4, 5 and 6, which may have no pin.
const PINS: [u8; 3] = [4, 5, 2];
const TEMPERATURE: u8 = 0x29;
const PWM: [u8; 6] = [0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF];
const DUTY: [u8; 6] = [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB];
/// Of a PWM register: the chip decides.
const SMART: u8 = 0x80;

/// The chip in a slot (0 or 1), if it is one of ours. Leaves it as it was found.
fn detect(p: &mut impl Ports, slot: u64) -> Result<Option<Place>> {
    let port: u16 = if slot == 0 { 0x2E } else { 0x4E };
    let id_now = |p: &mut dyn Ports| -> Result<u16> {
        let high = p.config_in(CONFIG_ID)?;
        Ok(u16::from_be_bytes([high, p.config_in(CONFIG_ID + 1)?]))
    };
    let known = |id: u16| CHIPS.iter().find(|c| c.0 == id);
    // The second chip stays in configuration mode, and answers oddly when that is entered
    // twice: ask first.
    let mut id = if slot == 1 { id_now(p)? } else { 0 };
    let entered = known(id).is_none();
    if entered {
        let last = if slot == 1 { 0xAA } else { 0x55 };
        for b in [0x87, 0x01, 0x55, last] {
            p.port_out(port, b)?;
        }
        id = id_now(p)?;
    }
    let place = match known(id) {
        Some(&(id, name, fans, temps)) => place(p, id, name, fans, temps),
        None => Ok(None),
    };
    if slot == 0 {
        // Out of configuration mode again, whatever came of it.
        p.config_out(0x02, 0x02)?;
    }
    place
}

/// Where the parts of a chip in configuration mode are.
fn place(
    p: &mut impl Ports,
    id: u16,
    name: &'static str,
    fans: usize,
    temps: usize,
) -> Result<Option<Place>> {
    p.find_parts()?;
    p.config_out(CONFIG_DEVICE, DEVICE_ENVIRONMENT)?;
    let on = p.config_in(CONFIG_ON)? & 1 != 0;
    let mut bases = [0u16; 2];
    for b in &mut bases {
        let high = p.config_in(CONFIG_BASE)?;
        *b = u16::from_be_bytes([high, p.config_in(CONFIG_BASE + 1)?]);
    }
    let base = bases[0];
    let mut ruled = false;
    if id != 0x8689 && id != 0x8696 {
        p.config_out(CONFIG_DEVICE, DEVICE_CONTROLLER)?;
        ruled = p.config_in(CONFIG_ON)? != 0;
    }
    let sane = on && base == bases[1] && base >= 0x100 && base & 0xF007 == 0;
    Ok(sane.then_some(Place {
        id,
        name,
        fans,
        temps,
        base,
        ruled,
    }))
}

/// What a fan did before it was set: its PWM and duty registers, and its bit of [`MAIN`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Before {
    pwm: u8,
    duty: u8,
    main: bool,
}

impl Before {
    fn to_text(self) -> String {
        format!("{} {} {}", self.pwm, self.duty, u8::from(self.main))
    }

    fn parse(s: &str) -> Option<Self> {
        let mut n = s.split(' ').map(str::parse::<u8>);
        let mut next = || n.next()?.ok();
        Some(Self {
            pwm: next()?,
            duty: next()?,
            main: next()? != 0,
        })
    }
}

/// One chip.
pub struct Chip<P> {
    ports: P,
    place: Place,
    fans: Vec<Fan>,
    temps: Vec<String>,
    before: Vec<Option<Before>>,
    /// Glances so far.
    glances: u32,
    /// The ISA bus is taken in turns with other programs; not in tests.
    turns: bool,
}

impl<P: Ports> Chip<P> {
    fn new(mut ports: P, slot: u64, place: Place, board: &str, via: &'static str) -> Result<Self> {
        let vendor = get(&mut ports, place.base, VENDOR)?;
        let configuration = get(&mut ports, place.base, CONFIGURATION)?;
        if !matches!(vendor, 0x90 | 0x7F) || configuration & 0x10 == 0 {
            return Err(format!("the {} doesn't answer as it should", place.name));
        }
        let (names, temps) = headers(board, place.id, &place);
        let fans: Vec<Fan> = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| Fan {
                id: format!("ite{slot}-fan{i}"),
                can: match place.ruled {
                    true => Can::No(
                        "The board's own controller drives it; LibreHardwareMonitor can set it"
                            .into(),
                    ),
                    false => Can::Yes,
                },
                floor: floor_of(&name).max(FLOOR),
                name,
                via,
                may_stop: false,
            })
            .collect();
        Ok(Self {
            ports,
            place,
            before: vec![None; fans.len()],
            fans,
            temps,
            glances: 0,
            turns: true,
        })
    }

    /// Does something with the chip, when it is our turn.
    fn turn<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let _bus = match self.turns {
            true => Some(IsaBus::take(TURN).ok_or("another program has the chip")?),
            false => None,
        };
        // Every register here is in bank 0, where there are banks.
        let banks = matches!(self.place.id, 0x8689 | 0x8696);
        if banks && self.get(BANK)? & 0x60 != 0 {
            return Err("another program has the chip".into());
        }
        f(self)
    }

    fn get(&mut self, reg: u8) -> Result<u8> {
        get(&mut self.ports, self.place.base, reg)
    }

    fn put(&mut self, reg: u8, v: u8) -> Result<()> {
        self.ports.port_out(self.place.base + 5, reg)?;
        self.ports.port_out(self.place.base + 6, v)
    }

    fn state(&mut self, i: usize) -> Result<Before> {
        Ok(Before {
            pwm: self.get(PWM[i])?,
            duty: self.get(DUTY[i])?,
            main: i < 3 && self.get(MAIN)? & (1 << i) != 0,
        })
    }

    /// Fan `i` runs in PWM mode, or (which only fans 1 to 3 can) at full speed.
    fn main(&mut self, i: usize, on: bool) -> Result<()> {
        if i >= 3 {
            return Ok(());
        }
        let now = self.get(MAIN)?;
        let want = match on {
            true => now | (1 << i),
            false => now & !(1 << i),
        };
        match want == now {
            true => Ok(()),
            false => self.put(MAIN, want),
        }
    }

    /// What [`temps`](Self::temps) are called in the settings.
    fn temp_id(&self, i: usize) -> String {
        format!("ite-{:x}-temp{i}", self.place.id)
    }

    fn temp(&mut self, i: usize) -> Result<Temp> {
        let t = self.get(TEMPERATURE + i as u8)? as i8;
        let name = &self.temps[i];
        Ok(Temp {
            id: self.temp_id(i),
            value: plausible(f32::from(t)),
            limit: limit_of(name),
            name: format!("{name} (board)"),
        })
    }

    /// Only what is wanted: every register takes some milliseconds through the firmware.
    fn glance(&mut self, fans: &[usize], temps: &[usize]) -> Result<Reading> {
        let mut out = Reading {
            fans: vec![Now::default(); self.fans.len()],
            ..Reading::default()
        };
        for &i in fans {
            out.fans[i].manual = Some(self.get(PWM[i])? & SMART == 0);
        }
        for &i in temps {
            out.temps.push(self.temp(i)?);
        }
        Ok(out)
    }

    fn look(&mut self) -> Result<Reading> {
        let pins = self.get(TACHOMETERS)?;
        let mut out = Reading::default();
        for i in 0..self.fans.len() {
            let pin = i < 3 || pins & (1 << PINS[i - 3]) != 0;
            let rpm = match pin {
                true => {
                    let (low, high) = TACHOMETER[i];
                    rpm(u16::from_le_bytes([self.get(low)?, self.get(high)?]))
                }
                false => None,
            };
            let s = self.state(i)?;
            let smart = s.pwm & SMART != 0;
            out.fans.push(Now {
                rpm,
                percent: (!smart).then(|| percent(s.duty)),
                manual: Some(!smart),
            });
        }
        for i in 0..self.temps.len() {
            out.temps.push(self.temp(i)?);
        }
        Ok(out)
    }
}

fn get(p: &mut impl Ports, base: u16, reg: u8) -> Result<u8> {
    p.port_out(base + 5, reg)?;
    p.port_in(base + 6)
}

/// Revolutions a minute from a tachometer's count.
fn rpm(count: u16) -> Option<u32> {
    match count {
        0..=0x3F => None, // more than it can count
        0xFFFF => Some(0),
        n => Some(1_350_000 / (u32::from(n) * 2)),
    }
}

fn percent(duty: u8) -> u8 {
    (f32::from(duty) * 100.0 / 255.0).round() as u8
}

/// The duty of a speed, rounded so that it reads back the same.
fn duty(percent: u8) -> u8 {
    (f32::from(percent.min(100)) * 255.0 / 100.0).round() as u8
}

/// What a board's fans and temperatures are called, as far as it is known.
fn headers(board: &str, id: u16, place: &Place) -> (Vec<String>, Vec<String>) {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let b = board.to_uppercase();
    if b.contains("X870E AORUS PRO") {
        match id {
            0x8696 => {
                return (
                    own(&[
                        "CPU fan",
                        "System fan 1",
                        "System fan 2",
                        "System fan 3",
                        "CPU optional fan",
                    ]),
                    own(&[
                        "System 1",
                        "Chipset",
                        "CPU",
                        "PCIe x16",
                        "VRM MOS",
                        "External 1",
                    ]),
                );
            }
            0x8695 => {
                return (
                    own(&["System fan 5 / pump", "System fan 6 / pump", "System fan 4"]),
                    own(&["PCIe x4", "External 2", "System 2"]),
                );
            }
            _ => {}
        }
    }
    let n = |what: &str, n: usize| (1..=n).map(|i| format!("{what} {i}")).collect();
    (
        // Not known which is the processor's: none may be slower than that.
        match id {
            0x8689 | 0x8696 => n("CPU or system fan", place.fans),
            _ => n("System fan or pump", place.fans),
        },
        n(place.name, place.temps),
    )
}

/// The board's chips through its firmware: none where that can't be asked.
pub fn firmware() -> Vec<Box<dyn Backend>> {
    let bios = smbios::read().unwrap_or_default();
    let mut out: Vec<Box<dyn Backend>> = Vec::new();
    for slot in 0..2 {
        let chip = Firmware::open(slot)
            .map_err(|e| e.message())
            .and_then(|p| open_slot(p, slot, &bios.board, "the board's firmware"));
        if let Ok(Some(chip)) = chip {
            out.push(Box::new(chip));
        }
    }
    out
}

/// Looks for the board's chips through PawnIO. `Err`: what is missing.
pub fn open() -> std::result::Result<Vec<Box<dyn Backend>>, Need> {
    let bios = smbios::read().unwrap_or_default();
    if !bios.board_maker.to_lowercase().contains("gigabyte") {
        return Err(Need {
            title: "Case and CPU fans".into(),
            text: "CrowShell reads them on Gigabyte's boards. On this one, LibreHardwareMonitor                    can, with Options > Remote web server > Run"
                .into(),
            help: Some(("Its website", MONITOR_PAGE)),
        });
    }
    let mut out: Vec<Box<dyn Backend>> = Vec::new();
    if !pawnio::installed() {
        return Err(Need {
            title: "1. Install PawnIO".into(),
            text: "A small, free, signed driver. It isn't part of CrowShell".into(),
            help: Some(("Get it", "https://pawnio.eu")),
        });
    }
    let Some(code) = pawnio::module("LpcIO").and_then(|p| std::fs::read(p).ok()) else {
        let folder = pawnio::module_folder().unwrap_or_default();
        return Err(Need {
            title: "2. Add LpcIO".into(),
            text: format!(
                "Get the modules, unpack them and choose LpcIO.bin; it goes into {}",
                folder.display()
            ),
            help: Some((
                "Get it",
                "https://github.com/namazso/PawnIO.Modules/releases",
            )),
        });
    };
    let mut why = None;
    for slot in 0..2 {
        let chip = Driver::open(&code, slot)
            .map_err(|e| e.message())
            .and_then(|p| open_slot(p, slot, &bios.board, "PawnIO"));
        match chip {
            Ok(chip) => out.extend(chip.map(|c| Box::new(c) as Box<dyn Backend>)),
            Err(e) => why = Some(e),
        }
    }
    match why {
        Some(e) if out.is_empty() => Err(Need {
            title: "PawnIO is installed, but doesn't answer".into(),
            text: match crow_win32::elevation::elevated() {
                true => e,
                false => "It needs an administrator".into(),
            },
            help: None,
        }),
        _ => Ok(out),
    }
}

const MONITOR_PAGE: &str = "https://github.com/LibreHardwareMonitor/LibreHardwareMonitor";

fn open_slot<P: Ports>(
    mut p: P,
    slot: u64,
    board: &str,
    via: &'static str,
) -> Result<Option<Chip<P>>> {
    let _bus = IsaBus::take(TURN).ok_or("another program has the chip")?;
    let Some(place) = detect(&mut p, slot)? else {
        return Ok(None);
    };
    Chip::new(p, slot, place, board, via).map(Some)
}

impl<P: Ports> Backend for Chip<P> {
    fn fans(&self) -> &[Fan] {
        &self.fans
    }

    fn read(&mut self) -> Result<Reading> {
        self.turn(Self::look)
    }

    fn read_wanted(&mut self, w: &Wanted) -> Result<Reading> {
        let fans: Vec<usize> = (0..self.fans.len())
            .filter(|&i| self.glances.is_multiple_of(CHECK) && w.fan(&self.fans[i].id))
            .collect();
        self.glances = self.glances.wrapping_add(1);
        let temps: Vec<usize> = (0..self.temps.len())
            .filter(|&i| limit_of(&self.temps[i]).is_some() || w.temp(&self.temp_id(i)))
            .collect();
        match fans.is_empty() && temps.is_empty() {
            // Nor does it have to be our turn then.
            true => Ok(Reading {
                fans: vec![Now::default(); self.fans.len()],
                ..Reading::default()
            }),
            false => self.turn(|c| c.glance(&fans, &temps)),
        }
    }

    fn before(&mut self, i: usize) -> Result<String> {
        let known = *self.before.get(i).ok_or("no such fan")?;
        let b = match known {
            Some(b) => b,
            None => self.turn(|c| c.state(i))?,
        };
        self.before[i] = Some(b);
        Ok(b.to_text())
    }

    fn adopt(&mut self, i: usize, before: &str) {
        let Some(old) = Before::parse(before).filter(|_| i < self.fans.len()) else {
            return;
        };
        // The note is out of date when the chip decides already: the PC started again since.
        let now = self.turn(|c| c.state(i));
        if now.is_ok_and(|n| n.pwm & SMART == 0) {
            self.before[i] = Some(old);
        }
    }

    fn set(&mut self, i: usize, percent: u8) -> Result<()> {
        if self.place.ruled || i >= self.fans.len() {
            return Err("it can't be set".into());
        }
        self.before(i)?;
        self.turn(|c| {
            let b = c.before[i].ok_or("it was not read")?;
            c.main(i, true)?;
            // The speed first, so that there is no moment with an old one.
            c.put(DUTY[i], duty(percent))?;
            let pwm = match c.place.id {
                0x8689 => 0x7F,
                _ => b.pwm & !SMART,
            };
            c.put(PWM[i], pwm)?;
            c.put(DUTY[i], duty(percent))?;
            match c.get(DUTY[i])? == duty(percent) {
                true => Ok(()),
                false => Err("the chip doesn't take the speed".into()),
            }
        })
    }

    fn give_back(&mut self, i: usize) -> Result<()> {
        let Some(b) = self.before.get(i).copied().flatten() else {
            return Ok(()); // never set
        };
        self.turn(|c| {
            c.put(DUTY[i], b.duty)?;
            c.put(PWM[i], b.pwm)?;
            c.main(i, b.main)
        })?;
        self.before[i] = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A chip made of tables.
    #[derive(Default)]
    struct Fake {
        slot: u64,
        id: u16,
        configuring: bool,
        keys: Vec<u8>,
        device: u8,
        config: HashMap<(u8, u8), u8>,
        index: u8,
        regs: HashMap<u8, u8>,
        base: u16,
        found: bool,
        /// Registers that were written.
        written: Vec<(u8, u8)>,
        /// And read.
        looked: Vec<u8>,
    }

    impl Fake {
        fn port(&self) -> u16 {
            if self.slot == 0 { 0x2E } else { 0x4E }
        }

        fn board(slot: u64, id: u16) -> Self {
            let mut f = Self {
                slot,
                id,
                base: 0xA40,
                configuring: slot == 1,
                ..Self::default()
            };
            f.config.insert((DEVICE_ENVIRONMENT, CONFIG_ON), 1);
            f.config.insert((DEVICE_ENVIRONMENT, CONFIG_BASE), 0x0A);
            f.config.insert((DEVICE_ENVIRONMENT, CONFIG_BASE + 1), 0x40);
            for (r, v) in [
                (VENDOR, 0x90),
                (CONFIGURATION, 0x19),
                (TACHOMETERS, 0b0001_0111),
                (MAIN, 0b0000_0001),
                (0x0D, 0x9B), // 667
                (0x18, 0x02),
                (0x0E, 0xFF),
                (0x19, 0xFF),
                (0x15, 0x82),
                (0x63, 0x40),
                (0x16, 0x00),
                (0x6B, 0x80),
                (0x2B, 61),
                (0x29, 0xC9), // -55: nothing connected
            ] {
                f.regs.insert(r, v);
            }
            f
        }
    }

    impl Ports for Fake {
        fn port_in(&mut self, port: u16) -> Result<u8> {
            assert!(self.found && port == self.base + 6, "a port it may not use");
            self.looked.push(self.index);
            Ok(self.regs.get(&self.index).copied().unwrap_or(0))
        }
        fn port_out(&mut self, port: u16, v: u8) -> Result<()> {
            if port == self.port() {
                self.keys.push(v);
                let last = if self.slot == 0 { 0x55 } else { 0xAA };
                if self.keys.ends_with(&[0x87, 0x01, 0x55, last]) {
                    self.configuring = true;
                }
                return Ok(());
            }
            assert!(self.found, "a port it may not use yet");
            if port == self.base + 5 {
                self.index = v;
            } else {
                assert_eq!(port, self.base + 6);
                self.regs.insert(self.index, v);
                self.written.push((self.index, v));
            }
            Ok(())
        }
        fn config_in(&mut self, reg: u8) -> Result<u8> {
            if !self.configuring {
                return Ok(0xFF);
            }
            let [high, low] = self.id.to_be_bytes();
            Ok(match reg {
                CONFIG_ID => high,
                r if r == CONFIG_ID + 1 => low,
                r => self.config.get(&(self.device, r)).copied().unwrap_or(0),
            })
        }
        fn config_out(&mut self, reg: u8, v: u8) -> Result<()> {
            match (reg, v) {
                (CONFIG_DEVICE, d) => self.device = d,
                (0x02, 0x02) => self.configuring = false,
                _ => panic!("configuration register {reg:#x} written"),
            }
            Ok(())
        }
        fn find_parts(&mut self) -> Result<()> {
            assert!(self.configuring);
            self.found = true;
            Ok(())
        }
    }

    const BOARD: &str = "X870E AORUS PRO ICE";

    fn chip(mut f: Fake) -> Chip<Fake> {
        let slot = f.slot;
        let place = detect(&mut f, slot).unwrap().unwrap();
        let mut c = Chip::new(f, slot, place, BOARD, "a test").unwrap();
        c.turns = false;
        c
    }

    #[test]
    fn finds_the_chips() {
        let mut f = Fake::board(0, 0x8696);
        let p = detect(&mut f, 0).unwrap().unwrap();
        assert_eq!((p.name, p.base, p.ruled), ("IT8696E", 0xA40, false));
        assert!(!f.configuring, "left again");
        // The second one is in configuration mode already, and stays there.
        let mut f = Fake::board(1, 0x8695);
        f.config.insert((DEVICE_CONTROLLER, CONFIG_ON), 1);
        let p = detect(&mut f, 1).unwrap().unwrap();
        assert!(p.ruled && f.configuring && f.keys.is_empty());
        // Others are left alone.
        let mut f = Fake::board(0, 0x8728);
        assert_eq!(detect(&mut f, 0).unwrap(), None);
        assert!(!f.configuring && f.written.is_empty() && !f.found);
        // An address that makes no sense.
        let mut f = Fake::board(0, 0x8696);
        f.config.insert((DEVICE_ENVIRONMENT, CONFIG_BASE + 1), 0x43);
        assert_eq!(detect(&mut f, 0).unwrap(), None);
    }

    #[test]
    fn reads_the_board() {
        let mut c = chip(Fake::board(0, 0x8696));
        let r = c.read().unwrap();
        assert_eq!(c.fans[0].name, "CPU fan");
        assert_eq!(c.fans[0].floor, 30);
        assert_eq!(r.fans[0].rpm, Some(1011));
        assert_eq!((r.fans[0].percent, r.fans[0].manual), (None, Some(false)));
        assert_eq!(r.fans[1].rpm, Some(0));
        assert_eq!(
            (r.fans[1].percent, r.fans[1].manual),
            (Some(50), Some(true))
        );
        assert_eq!(r.fans[4].rpm, None, "no pin");
        assert_eq!(r.temps[0].value, None);
        assert_eq!(r.temps[2].name, "CPU (board)");
        assert_eq!(
            (r.temps[2].value, r.temps[2].limit),
            (Some(61.0), Some(94.0))
        );
        assert!(c.ports.written.is_empty(), "reading changes nothing");
    }

    #[test]
    fn reads_only_what_is_wanted() {
        let mut c = chip(Fake::board(0, 0x8696));
        c.ports.looked.clear();
        let r = c
            .read_wanted(&Wanted {
                fans: vec!["ite0-fan1".into()],
                temps: vec!["ite-8696-temp0".into(), "gpu0-core".into()],
            })
            .unwrap();
        assert_eq!(r.fans.len(), c.fans.len());
        assert_eq!(r.fans[1].manual, Some(true));
        assert_eq!(r.fans[0], Now::default());
        // The one that is followed, and those with a limit: the processor and the VRM.
        let ids: Vec<&str> = r.temps.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["ite-8696-temp0", "ite-8696-temp2", "ite-8696-temp4"]);
        assert_eq!(r.temps[1].value, Some(61.0));
        assert_eq!(c.ports.looked, [BANK, 0x16, 0x29, 0x2B, 0x2D]);
        // The fan itself only now and then.
        let w = Wanted {
            fans: vec!["ite0-fan1".into()],
            ..Wanted::default()
        };
        for i in 1..=CHECK {
            let r = c.read_wanted(&w).unwrap();
            assert_eq!(r.fans[1].manual, (i == CHECK).then_some(true));
        }
        // Nothing of the second chip.
        let mut c = chip(Fake::board(1, 0x8695));
        c.ports.looked.clear();
        let r = c.read_wanted(&Wanted::default()).unwrap();
        assert_eq!((r.fans.len(), r.temps.len()), (3, 0));
        assert!(c.ports.looked.is_empty());
    }

    #[test]
    fn sets_and_gives_back() {
        let mut c = chip(Fake::board(0, 0x8696));
        let was = c.ports.regs.clone();
        assert_eq!(c.before(1).unwrap(), "0 128 0");
        c.set(0, 45).unwrap();
        c.set(1, 60).unwrap();
        c.set(1, 70).unwrap();
        let r = c.read().unwrap();
        assert_eq!(
            (r.fans[0].percent, r.fans[0].manual),
            (Some(45), Some(true))
        );
        assert_eq!(r.fans[1].percent, Some(70));
        assert_eq!(c.ports.regs[&MAIN], 0b11);
        for i in [0, 1, 2] {
            c.give_back(i).unwrap();
        }
        let now: HashMap<u8, u8> = c.ports.regs.clone();
        for (r, v) in &was {
            assert_eq!(now.get(r), Some(v), "register {r:#x}");
        }
    }

    #[test]
    fn another_process_gives_back() {
        let mut c = chip(Fake::board(0, 0x8696));
        let note = c.before(0).unwrap();
        c.set(0, 45).unwrap();
        // The process that set it is gone.
        let mut left = Fake::board(0, 0x8696);
        left.regs = c.ports.regs.clone();
        let mut c = chip(left);
        c.adopt(0, &note);
        c.give_back(0).unwrap();
        assert_eq!((c.ports.regs[&0x15], c.ports.regs[&0x63]), (0x82, 0x40));
        // A note from before the PC was started again.
        let mut c = chip(Fake::board(0, 0x8696));
        c.adopt(0, "131 7 1");
        c.give_back(0).unwrap();
        assert!(c.ports.written.is_empty());
        c.adopt(0, "nonsense");
        c.adopt(77, "1 2 3");
        assert_eq!(Before::parse("1 2"), None);
    }

    #[test]
    fn fans_of_the_boards_own_controller_are_only_read() {
        let mut f = Fake::board(1, 0x8695);
        f.config.insert((DEVICE_CONTROLLER, CONFIG_ON), 1);
        let mut c = chip(f);
        assert!(c.fans.iter().all(|f| matches!(f.can, Can::No(_))));
        assert!(c.set(0, 80).is_err());
        assert!(c.ports.written.is_empty());
        assert_eq!(c.fans[0].floor, 60, "it may be a pump");
    }

    #[test]
    fn a_chip_in_use_is_left_alone() {
        let mut c = chip(Fake::board(0, 0x8696));
        c.ports.regs.insert(BANK, 0x20);
        assert!(c.read().is_err() && c.set(0, 50).is_err());
        assert!(c.ports.written.is_empty());
    }

    /// What the parts of the second chip are set to: what way there is to its controller. On
    /// an X870E AORUS PRO ICE, part 15 is on, at 0xFE010000, and no part has 0x3F0 or 0x3F4.
    #[test]
    #[ignore = "asks this PC's firmware; only reads"]
    fn parts_of_the_second_chip() {
        let _com = crow_win32::com::init_mta();
        let mut p = Firmware::open(1).unwrap();
        let _bus = IsaBus::take(TURN).unwrap();
        let place = detect(&mut p, 1).unwrap().unwrap();
        eprintln!("{place:?}");
        for part in 0..=0x1F {
            p.config_out(CONFIG_DEVICE, part).unwrap();
            let mut r = [0; 5];
            for (r, reg) in r.iter_mut().zip([CONFIG_ON, 0x60, 0x61, 0x62, 0x63]) {
                *r = p.config_in(reg).unwrap();
            }
            eprintln!("{part:02X}: {r:02X?}");
            if part == DEVICE_CONTROLLER {
                for reg in [0xF4, 0xF5, 0xF6, 0xFC] {
                    eprintln!("    {reg:02X} = {:02X}", p.config_in(reg).unwrap());
                }
            }
        }
        p.config_out(CONFIG_DEVICE, DEVICE_ENVIRONMENT).unwrap();
    }

    #[test]
    fn speeds() {
        assert_eq!(rpm(0xFFFF), Some(0));
        assert_eq!(rpm(0), None);
        assert_eq!(rpm(675), Some(1000));
        for p in 0..=100 {
            assert_eq!(percent(duty(p)), p);
        }
    }
}
