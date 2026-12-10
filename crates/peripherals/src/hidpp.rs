//! HID++, the protocol of Logitech's devices: questions and answers over the collections a
//! device or a receiver keeps for its settings. A device says itself which features it has, so
//! nothing here depends on its model.
//!
//! - Logitech's drafts of HID++ 2.0 and of its features:
//!   <https://lekensteyn.nl/files/logitech/> and <https://drive.google.com/folderview?id=0BxbRzx7vEV7eWmgwazJ3NUFfQ28>
//! - Receivers (HID++ 1.0): <https://lekensteyn.nl/files/logitech/logitech_hidpp10_specification_for_Unifying_Receivers.pdf>
//!
//! A question is `[report, device, feature, function << 4 | us, parameters...]`, and its answer
//! begins with the same four bytes. The maker's program asks at the same time and its answers
//! come here too: "us" tells them apart.

use std::time::{Duration, Instant};

use crow_win32::hid::Device;
use crow_win32::hidio::{self, Channel};

use crate::{Error, refused};

pub const VENDOR: u16 = 0x046D;

const SHORT: u8 = 0x10;
const LONG: u8 = 0x11;
/// The device number of a receiver, and of a device that is plugged in itself.
pub const ITSELF: u8 = 0xFF;
/// Our number, which a device gives back.
const US: u8 = 0x0D;
/// How long a device may take. A mouse that is off doesn't answer at all.
const PATIENCE: Duration = Duration::from_millis(700);
/// "Busy": asked again so often.
const TRIES: usize = 3;

/// What went wrong.
#[derive(Debug)]
pub enum Trouble {
    /// The device is off, asleep or out of reach.
    Off,
    /// It doesn't want to, with the protocol's number for why.
    No(u8),
    /// It has no such feature.
    Missing,
    Broken(Error),
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        Self::Broken(e)
    }
}

impl From<Trouble> for Error {
    fn from(t: Trouble) -> Self {
        match t {
            Trouble::Off => refused("it doesn't answer: is it switched on?"),
            Trouble::No(2 | 3) => refused("the device doesn't know that value"),
            Trouble::No(5) => refused("the device doesn't allow that"),
            Trouble::No(n) => refused(&format!("the device refused it (error {n})")),
            Trouble::Missing => refused("the device doesn't have that"),
            Trouble::Broken(e) => e,
        }
    }
}

pub type Answer<T> = core::result::Result<T, Trouble>;

/// What reports go over: the real thing, or a made-up device in the tests.
pub trait Link {
    fn send(&mut self, report: &[u8]) -> Result<(), Error>;
    /// The reports that come next; none when nothing comes in time.
    fn receive(&mut self, time: Duration) -> Result<Vec<Vec<u8>>, Error>;
}

/// The collections of a receiver or device.
pub struct Usb {
    channels: Vec<Channel>,
    short: Option<usize>,
    long: Option<usize>,
}

/// The collections for HID++ of one thing that is plugged in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paths {
    pub product: u16,
    pub name: String,
    /// What of its path all its collections share.
    pub port: String,
    pub short: Option<String>,
    pub long: Option<String>,
}

/// Which of the connected HID devices speak HID++.
pub fn speakers(devices: &[Device]) -> Vec<Paths> {
    let mut out: Vec<Paths> = Vec::new();
    for d in devices.iter().filter(|d| d.vendor == VENDOR) {
        let long = match (d.usage_page, d.usage) {
            (0xFF00, 1) => false,
            (0xFF00, 2) => true,
            // Newer devices; the low byte says which of the reports it is.
            (0xFF43, u) if u & 0xFF == 2 => true,
            (0xFF43, u) if u & 0xFF == 1 => false,
            _ => continue,
        };
        let port = port_of(&d.path);
        let i = match out.iter().position(|p| p.port == port) {
            Some(i) => i,
            None => {
                out.push(Paths {
                    product: d.product,
                    port,
                    ..Default::default()
                });
                out.len() - 1
            }
        };
        let p = &mut out[i];
        if p.name.is_empty() {
            p.name = d.name.clone();
        }
        match long {
            true => p.long = Some(d.path.clone()),
            false => p.short = Some(d.path.clone()),
        }
    }
    out
}

/// What the collections of one interface share of their paths: without the collection's number
/// and the instance's last part (pure; unit tested).
fn port_of(path: &str) -> String {
    let p = path.to_ascii_lowercase();
    let mut parts = p.split('#');
    let (_, device, instance) = (parts.next(), parts.next(), parts.next());
    let device = device.unwrap_or_default();
    let device = device.split("&col").next().unwrap_or(device);
    let instance = instance.unwrap_or_default();
    let instance = instance.rsplit_once('&').map_or(instance, |(a, _)| a);
    format!("{device}#{instance}")
}

impl Usb {
    pub fn open(p: &Paths) -> Result<Self, Error> {
        let mut channels = Vec::new();
        let mut open = |path: &Option<String>| -> Result<Option<usize>, Error> {
            let Some(path) = path else { return Ok(None) };
            channels.push(Channel::open(path)?);
            Ok(Some(channels.len() - 1))
        };
        let short = open(&p.short)?;
        let long = open(&p.long)?;
        Ok(Self {
            channels,
            short,
            long,
        })
    }
}

impl Link for Usb {
    fn send(&mut self, report: &[u8]) -> Result<(), Error> {
        let i = match report.first() {
            Some(&SHORT) => self.short,
            _ => self.long,
        };
        match i {
            Some(i) => self.channels[i].write(report),
            None => Err(refused("it doesn't take such reports")),
        }
    }

    fn receive(&mut self, time: Duration) -> Result<Vec<Vec<u8>>, Error> {
        let all: Vec<&Channel> = self.channels.iter().collect();
        Ok(hidio::read_any(&all, time)?
            .into_iter()
            .map(|(_, r)| r)
            .collect())
    }
}

/// Asks register `register` of a receiver; `long`: one whose answer is long.
pub fn register(l: &mut dyn Link, register: u8, long: bool, what: [u8; 2]) -> Answer<Vec<u8>> {
    let sub = if long { 0x83 } else { 0x81 };
    l.send(&[SHORT, ITSELF, sub, register, what[0], what[1], 0])?;
    let until = Instant::now() + PATIENCE;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        for r in l.receive(left)? {
            match r.as_slice() {
                [SHORT | LONG, ITSELF, s, g, rest @ ..] if (*s, *g) == (sub, register) => {
                    return Ok(rest.to_vec());
                }
                [SHORT, ITSELF, 0x8F, s, g, e, ..] if (*s, *g) == (sub, register) => {
                    return Err(Trouble::No(*e));
                }
                _ => {}
            }
        }
    }
    Err(Trouble::Off)
}

/// Asks a device one question.
pub fn ask(
    l: &mut dyn Link,
    device: u8,
    feature: u8,
    function: u8,
    with: &[u8],
) -> Answer<Vec<u8>> {
    let mut tries = 0;
    loop {
        tries += 1;
        match ask_once(l, device, feature, function, with) {
            Err(Trouble::No(8)) if tries < TRIES => {
                std::thread::sleep(Duration::from_millis(40));
            }
            r => return r,
        }
    }
}

fn ask_once(
    l: &mut dyn Link,
    device: u8,
    feature: u8,
    function: u8,
    with: &[u8],
) -> Answer<Vec<u8>> {
    let who = function << 4 | US;
    let mut q = [0u8; 20];
    q[..4].copy_from_slice(&[LONG, device, feature, who]);
    let n = with.len().min(16);
    q[4..4 + n].copy_from_slice(&with[..n]);
    l.send(&q)?;
    let until = Instant::now() + PATIENCE;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        for r in l.receive(left)? {
            match r.as_slice() {
                [SHORT | LONG, d, f, w, rest @ ..] if (*d, *f, *w) == (device, feature, who) => {
                    let mut a = rest.to_vec();
                    a.resize(a.len().max(16), 0);
                    return Ok(a);
                }
                [_, d, 0xFF, f, w, e, ..] if (*d, *f, *w) == (device, feature, who) => {
                    return Err(Trouble::No(*e));
                }
                // The receiver's own: there is no such device now, or it is busy.
                [SHORT, d, 0x8F, f, w, e, ..] if (*d, *f, *w) == (device, feature, who) => {
                    return Err(match *e {
                        7 => Trouble::No(8),
                        4 | 8 | 9 => Trouble::Off,
                        e => Trouble::No(e),
                    });
                }
                _ => {}
            }
        }
    }
    Err(Trouble::Off)
}

/// A device, and where its features are, as far as they were asked for.
pub struct Talk<'a> {
    link: &'a mut dyn Link,
    device: u8,
    known: Vec<(u16, u8)>,
}

impl<'a> Talk<'a> {
    pub fn new(link: &'a mut dyn Link, device: u8) -> Self {
        Self {
            link,
            device,
            known: vec![(0, 0)],
        }
    }

    /// Its number at the receiver, or [`ITSELF`].
    pub fn device(&self) -> u8 {
        self.device
    }

    /// Whether it is there; which version of the protocol it speaks.
    pub fn version(&mut self) -> Answer<(u8, u8)> {
        let a = ask(self.link, self.device, 0, 1, &[0, 0, 0x5A])?;
        Ok((a[0], a[1]))
    }

    /// Where a feature is.
    pub fn index(&mut self, feature: u16) -> Answer<u8> {
        if let Some((_, i)) = self.known.iter().find(|(f, _)| *f == feature) {
            return match i {
                0 if feature != 0 => Err(Trouble::Missing),
                i => Ok(*i),
            };
        }
        let a = ask(self.link, self.device, 0, 0, &feature.to_be_bytes())?;
        self.known.push((feature, a[0]));
        match a[0] {
            0 => Err(Trouble::Missing),
            i => Ok(i),
        }
    }

    pub fn has(&mut self, feature: u16) -> bool {
        self.index(feature).is_ok()
    }

    pub fn call(&mut self, feature: u16, function: u8, with: &[u8]) -> Answer<Vec<u8>> {
        let i = self.index(feature)?;
        ask(self.link, self.device, i, function, with)
    }

    /// All its features: number, flags and version.
    pub fn features(&mut self) -> Answer<Vec<(u16, u8, u8)>> {
        let n = self.call(0x0001, 0, &[])?[0];
        let mut out = Vec::new();
        for i in 1..=n {
            let a = self.call(0x0001, 1, &[i])?;
            let f = u16::from_be_bytes([a[0], a[1]]);
            if !self.known.iter().any(|k| k.0 == f) {
                self.known.push((f, i));
            }
            out.push((f, a[2], a[3]));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collections_of_one_thing() {
        let d = |path: &str, usage_page, usage| Device {
            path: path.into(),
            vendor: VENDOR,
            product: 0xC54D,
            usage_page,
            usage,
            name: "USB Receiver".into(),
            ..Default::default()
        };
        let all = [
            d(
                r"\\?\HID#VID_046D&PID_C54D&MI_02&Col01#c&34a640a4&0&0000#{4d1e}",
                0xFF00,
                1,
            ),
            d(
                r"\\?\HID#VID_046D&PID_C54D&MI_00#c&e460828&0&0000#{4d1e}",
                1,
                2,
            ),
            d(
                r"\\?\HID#VID_046D&PID_C54D&MI_02&Col02#c&34a640a4&0&0001#{4d1e}",
                0xFF00,
                2,
            ),
        ];
        let s = speakers(&all);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].port, "vid_046d&pid_c54d&mi_02#c&34a640a4&0");
        assert!(s[0].short.is_some() && s[0].long.is_some());
    }
}
