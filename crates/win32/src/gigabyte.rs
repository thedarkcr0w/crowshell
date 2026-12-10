//! What the firmware of Gigabyte's boards lets administrators do: their BIOS has a WMI class
//! (`GSA1_ACPIMethod` in `root\WMI`), which Gigabyte's own software uses, with methods that
//! read and write I/O ports. No driver is needed for it: Windows' own ACPI driver runs the
//! BIOS's code. Gigabyte doesn't document it; what its methods are called and take is in the
//! class itself.
//!
//! It could do much more than is good for a PC, so [`Ports`] only lets through what talking to
//! a fan controller takes: the two ports a Super I/O chip is configured by (for finding its
//! parts, never for changing them) and the two of its environment controller, and of that one
//! only the registers that fans are set with.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/implementing-wmi>
//! - <https://docs.kernel.org/hwmon/it87.html>

use crate::hw::wmi::{Arg, Method, Wmi, quoted};

const CLASS: &str = "GSA1_ACPIMethod";

/// The ports of a Super I/O chip, through the firmware. Blocks for some milliseconds each:
/// worker threads only, with COM initialized on them. Takes an administrator.
pub struct Ports {
    wmi: Wmi,
    input: Method,
    output: Method,
    config: u16,
    /// Where the chip says its environment controller is.
    base: Option<u16>,
    /// The register chosen last.
    register: u8,
    /// The registers that may be written.
    allowed: &'static [u8],
}

/// Why something is not done.
fn refused() -> crate::Error {
    windows::Win32::Foundation::E_ACCESSDENIED.into()
}

/// The board's firmware has the class.
pub fn there() -> bool {
    path().is_some()
}

fn path() -> Option<(Wmi, String)> {
    let wmi = Wmi::connect(r"root\WMI").ok()?;
    let rows = wmi.query(
        &format!("SELECT InstanceName FROM {CLASS}"),
        &["InstanceName"],
    );
    let name = rows.ok()?.first()?.first()?.text()?.to_string();
    let path = format!("{CLASS}.InstanceName=\"{}\"", quoted(&name));
    Some((wmi, path))
}

impl Ports {
    /// The chip that is configured at `config` (0x2E or 0x4E), whose registers in `allowed`
    /// may be written.
    pub fn open(config: u16, allowed: &'static [u8]) -> crate::Result<Self> {
        if ![0x2E, 0x4E].contains(&config) {
            return Err(refused());
        }
        let (wmi, path) = path().ok_or_else(crate::Error::empty)?;
        Ok(Self {
            input: wmi.method(CLASS, &path, "PIORead8")?,
            output: wmi.method(CLASS, &path, "PIOWrite8")?,
            wmi,
            config,
            base: None,
            register: 0,
            allowed,
        })
    }

    fn read(&self, port: u16) -> crate::Result<u8> {
        let out = self
            .input
            .run(&self.wmi, &[("port", Arg::Number(port.into()))])?;
        let n = out.get("data").number().ok_or_else(crate::Error::empty)?;
        Ok(n as u8)
    }

    fn write(&self, port: u16, v: u8) -> crate::Result<()> {
        let args = [("port", Arg::Number(port.into())), ("data", Arg::Byte(v))];
        self.output.run(&self.wmi, &args).map(drop)
    }

    /// Reads the environment controller's chosen register.
    pub fn port_in(&mut self, port: u16) -> crate::Result<u8> {
        match self.base {
            Some(b) if port == b + 6 => self.read(port),
            _ => Err(refused()),
        }
    }

    /// Enters the configuration, chooses a register, or writes one that may be written.
    pub fn port_out(&mut self, port: u16, v: u8) -> crate::Result<()> {
        match self.base {
            _ if port == self.config && [0x87, 0x01, 0x55, 0xAA].contains(&v) => {}
            Some(b) if port == b + 5 => self.register = v,
            Some(b) if port == b + 6 && self.allowed.contains(&self.register) => {}
            _ => return Err(refused()),
        }
        self.write(port, v)
    }

    /// Reads one of the chip's configuration registers.
    pub fn config_in(&mut self, register: u8) -> crate::Result<u8> {
        self.write(self.config, register)?;
        self.read(self.config + 1)
    }

    /// Chooses one of the chip's parts, or leaves the configuration: nothing else is changed
    /// in it.
    pub fn config_out(&mut self, register: u8, v: u8) -> crate::Result<()> {
        let fine = register == 0x07 || (register, v) == (0x02, 0x02);
        if !fine {
            return Err(refused());
        }
        self.write(self.config, register)?;
        self.write(self.config + 1, v)
    }

    /// Reads where the environment controller (part 4) is, while the chip is being
    /// configured. Its ports can be used from then on.
    pub fn find_parts(&mut self) -> crate::Result<()> {
        self.config_out(0x07, 0x04)?;
        let high = self.config_in(0x60)?;
        let base = u16::from_be_bytes([high, self.config_in(0x61)?]);
        // As the chip's data sheet has it, and above what belongs to the board itself.
        self.base = (base & 0xF007 == 0 && base >= 0x200).then_some(base);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long the firmware takes, and whether it stops the other processors meanwhile.
    #[test]
    #[ignore = "asks this PC's firmware; only reads"]
    fn how_fast() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        let _com = crate::com::init_mta();
        let p = Ports::open(0x2E, &[]).unwrap();
        static STOP: AtomicBool = AtomicBool::new(false);
        let watch = || {
            std::thread::spawn(|| {
                let (mut worst, mut over) = (Duration::ZERO, 0);
                let mut last = Instant::now();
                while !STOP.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let gap = now - last;
                    worst = worst.max(gap);
                    over += usize::from(gap > Duration::from_micros(100));
                    last = now;
                }
                (worst, over)
            })
        };
        for calls in [0, 300] {
            STOP.store(false, Ordering::Relaxed);
            let threads: Vec<_> = (0..4).map(|_| watch()).collect();
            let start = Instant::now();
            for _ in 0..calls {
                p.read(0x2E).unwrap();
            }
            let took = start.elapsed();
            std::thread::sleep(Duration::from_secs(1).saturating_sub(took));
            let whole = start.elapsed();
            STOP.store(true, Ordering::Relaxed);
            for t in threads {
                eprintln!(
                    "{calls} calls in {took:?} of {whole:?}: {:?}",
                    t.join().unwrap()
                );
            }
        }
    }

    #[test]
    fn other_ports_are_refused() {
        assert!(Ports::open(0x70, &[]).is_err());
    }
}
