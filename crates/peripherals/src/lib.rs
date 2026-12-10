//! The mice, keyboards, headsets and controllers that are connected: what they are, how full
//! their batteries are, and what can be set on each.
//!
//! Each maker has a file of its own with a function that finds its devices ([`MAKERS`]) and a
//! [`Peripheral`] for each. What a device has to set is told as a [`Sheet`] of plain controls,
//! so that the page in Settings needs to know nothing about makers.
//!
//! Everything here talks to devices: worker threads only. Nothing stays open in between, so a
//! mouse goes to sleep when it wants to, and the maker's own program goes on working.

#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

pub mod ajazz;
pub mod batteries;
pub mod hidpp;
mod logitech;
pub mod mchose;
mod onboard;
mod plain;

pub use crow_win32::hid::Device;
pub use crow_win32::hidio::{Channel, refused};

pub use crow_win32::{Error, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Kind {
    Mouse,
    Keyboard,
    Headset,
    Controller,
    /// A laptop's or a UPS's own battery.
    Battery,
    #[default]
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Connection {
    Cable,
    /// By radio, through a receiver in a USB port.
    Receiver,
    Bluetooth,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Battery {
    pub percent: u8,
    /// The device only says "low" or "full", and `percent` is a guess.
    pub roughly: bool,
    pub charging: bool,
}

/// What there is to say about a device.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Info {
    /// Finds it again the next time: the same as long as it is plugged in the same way.
    pub id: String,
    pub name: String,
    pub maker: String,
    pub kind: Kind,
    pub connection: Connection,
    /// Vendor and product id of what is plugged in: for a device behind a receiver, the
    /// receiver's.
    pub usb: (u16, u16),
    /// It is switched off, asleep or out of reach: only its receiver answers.
    pub off: bool,
    /// As it was when it was found, or [`Peripheral::battery`] was asked.
    pub battery: Option<Battery>,
    /// Plain facts for people: ("Firmware", "MPM 25.01").
    pub facts: Vec<(String, String)>,
}

/// One thing to set on a device.
#[derive(Clone, PartialEq, Debug)]
pub struct Setting {
    /// The maker's own name for it, for [`Peripheral::set`].
    pub id: String,
    pub title: String,
    /// A line under the title.
    pub sub: String,
    pub control: Control,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Control {
    /// Something that is only told.
    Fact(String),
    Switch(bool),
    /// One of several; `now` is which, when it is known.
    Choice {
        options: Vec<String>,
        now: Option<usize>,
    },
    /// A number to drag, `step` apart, and what it is called: 800 and "DPI".
    Number {
        least: i32,
        most: i32,
        step: i32,
        now: i32,
        unit: &'static str,
    },
    Color(u8, u8, u8),
    /// A button. `twice`: it has to be clicked twice, as it can't be undone.
    Button {
        label: String,
        twice: bool,
    },
}

/// What a [`Setting`] is to become.
#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Switch(bool),
    /// One of the options, from 0.
    Choice(usize),
    Number(i32),
    Color(u8, u8, u8),
    /// The button was clicked.
    Press,
}

/// Settings that belong together.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Section {
    pub title: String,
    /// A paragraph under the title.
    pub about: String,
    /// Shown only after a click on its title: long lists, such as every key of a keyboard.
    pub folded: bool,
    pub settings: Vec<Setting>,
}

/// Everything there is to set on a device, read from it just now.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sheet {
    /// What the user should know first: that the maker's program will change it back.
    pub notes: Vec<String>,
    pub sections: Vec<Section>,
    /// Whether it has lights that can be colored; `None` when that isn't known.
    pub lights: Option<bool>,
}

/// A connected device. Every function but [`Peripheral::info`] talks to it: it opens it, asks
/// and closes it again.
pub trait Peripheral: Send {
    fn info(&self) -> &Info;

    /// How full its battery is now; `None` when it has none, or doesn't say.
    fn battery(&mut self) -> Result<Option<Battery>> {
        Ok(self.info().battery)
    }

    /// What can be set, with what it is set to; empty for a device we only know by name.
    fn sheet(&mut self) -> Result<Sheet> {
        Ok(Sheet::default())
    }

    /// Sets one of the things of [`Peripheral::sheet`].
    fn set(&mut self, _id: &str, _value: &Value) -> Result<()> {
        Err(refused("it can't be set"))
    }
}

/// Finds a maker's devices among the HID devices that are connected. What it returns knows
/// its name, kind and battery; devices that are not its own are none of its business. One that
/// is known to be there but is switched off is returned too, with [`Info::off`].
pub type Find = fn(&[Device]) -> Vec<Box<dyn Peripheral>>;

/// One for each maker.
const MAKERS: &[Find] = &[logitech::find, mchose::find, ajazz::find];

/// The devices whose makers we know.
fn known(devices: &[Device]) -> Vec<Box<dyn Peripheral>> {
    MAKERS.iter().flat_map(|find| find(devices)).collect()
}

/// All mice, keyboards and headsets that are connected: those that can be set up here, and the
/// others.
pub fn connected() -> Vec<Box<dyn Peripheral>> {
    let devices = crow_win32::hid::devices();
    let mut all = known(&devices);
    let usb: Vec<(u16, u16)> = all.iter().map(|p| p.info().usb).collect();
    all.extend(plain::find(&devices, &usb));
    all
}
