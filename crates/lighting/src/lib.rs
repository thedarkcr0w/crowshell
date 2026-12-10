//! The PC's lights (RGB): which devices have them and how each can be controlled
//! ([`backend`]), what they show ([`effect`]), the saved settings ([`config`]), and the worker
//! process that applies them ([`worker`], `crowshell-settings --lighting`).
//!
//! Safety: the only HID devices written to are those that follow the HID LampArray standard
//! (`crow_win32::lamparray`). Graphics cards are reached through NVIDIA's user-mode driver,
//! only the ones that are known exactly, and only after the user said yes
//! (`crow_win32::cardlights`, [`backend::cards`]). Everything else goes through a program the
//! maker or the user runs (OpenRGB, GoXLR Utility, Razer Chroma, SteelSeries GG), over its
//! documented local interface. No kernel drivers, nothing on the motherboard's SMBus, no
//! firmware or flash writes: what is set is gone when the device restarts, and the worker
//! sets it again at sign-in.

#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

pub mod backend;
pub mod config;
pub mod effect;
pub mod http;
pub mod json;
mod others;
pub mod worker;

pub use config::{Config, Mode};
pub use effect::{Effect, Look};

/// A color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// "#0a84ff" or "0a84ff" (also the short "#08f").
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        match s.len() {
            6 => Some(Self((v >> 16) as u8, (v >> 8) as u8, v as u8)),
            3 => {
                let d = |shift: u32| ((v >> shift) & 0xF) as u8 * 17;
                Some(Self(d(8), d(4), d(0)))
            }
            _ => None,
        }
    }

    /// "#0a84ff"
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// Hue, saturation and value, each 0 to 1.
    pub fn from_hsv(h: f32, s: f32, v: f32) -> Self {
        let h = h.rem_euclid(1.0) * 6.0;
        let part = |n: f32| {
            let k = (n + h).rem_euclid(6.0);
            let f = v - v * s * k.min(4.0 - k).clamp(0.0, 1.0);
            (f * 255.0).round() as u8
        };
        Self(part(5.0), part(3.0), part(1.0))
    }

    pub fn hsv(self) -> (f32, f32, f32) {
        let [r, g, b] = [self.0, self.1, self.2].map(|c| f32::from(c) / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, if max == 0.0 { 0.0 } else { d / max }, max)
    }

    /// Darker: each part times `k` (0 to 1).
    pub fn scaled(self, k: f32) -> Self {
        let f = |c: u8| (f32::from(c) * k.clamp(0.0, 1.0)).round() as u8;
        Self(f(self.0), f(self.1), f(self.2))
    }
}

/// What sort of device the lights are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    Keyboard,
    Mouse,
    Mousepad,
    Headset,
    Memory,
    Motherboard,
    Gpu,
    Cooler,
    Strip,
    Case,
    Mixer,
    Controller,
    #[default]
    Other,
}

/// A device whose lights can be controlled.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    /// Stays the same from start to start; names the device in the settings file.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Where each light is along the device, 0 (left) to 1; one entry per light that can
    /// have its own color. Empty until it is known how many there are.
    pub lights: Vec<f32>,
    /// How it is controlled: "Windows' lighting standard (LampArray)".
    pub via: &'static str,
    /// Anything else worth knowing, or empty.
    pub note: String,
    /// Windows' own Dynamic Lighting also sets this device's colors.
    pub windows_too: bool,
    /// It is only touched because the user said yes to it ([`Config::allow`]).
    pub consent: bool,
}

impl Info {
    /// Lights are left as they are until the user chooses otherwise: a mixer's button colors
    /// say which channel is muted.
    pub fn left_alone_at_first(&self) -> bool {
        self.kind == Kind::Mixer
    }
}

/// A connected device that has (or may have) lights which can't be controlled now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    pub name: String,
    pub kind: Kind,
    /// Why, and what would make it work.
    pub reason: String,
    /// A page that helps: label and address.
    pub help: Option<(&'static str, &'static str)>,
    /// What the user can have CrowShell do about it.
    pub offer: Option<Offer>,
}

/// Saying yes to a device ([`Config::allow`]), or having it tried again
/// ([`backend::cards::try_again`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub label: &'static str,
    /// The device's [`Info::id`].
    pub id: String,
}

/// What is connected: devices under control, and devices that are not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Survey {
    pub devices: Vec<Info>,
    pub others: Vec<Other>,
}

/// Looks for devices; reads only. Takes up to a few seconds (programs are asked over the
/// network interface): call it on a worker thread.
pub fn survey() -> Survey {
    let found = backend::find();
    Survey {
        devices: found.iter().map(|l| l.info().clone()).collect(),
        others: others::find(&found),
    }
}

/// Letters and digits of a name, lower case, joined with dashes (for [`Info::id`]).
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_from_text() {
        assert_eq!(Rgb::parse("#0a84FF"), Some(Rgb(10, 132, 255)));
        assert_eq!(Rgb::parse("0f8"), Some(Rgb(0, 255, 136)));
        for bad in ["", "#12", "#12345", "red", "#ééé", "+12345"] {
            assert_eq!(Rgb::parse(bad), None);
        }
        assert_eq!(Rgb(10, 132, 255).hex(), "#0a84ff");
    }

    #[test]
    fn hue_saturation_value() {
        assert_eq!(Rgb::from_hsv(0.0, 1.0, 1.0), Rgb(255, 0, 0));
        assert_eq!(Rgb::from_hsv(1.0 / 3.0, 1.0, 1.0), Rgb(0, 255, 0));
        assert_eq!(Rgb::from_hsv(2.0 / 3.0, 1.0, 1.0), Rgb(0, 0, 255));
        assert_eq!(Rgb::from_hsv(0.4, 0.0, 1.0), Rgb(255, 255, 255));
        for c in [
            Rgb(10, 132, 255),
            Rgb(200, 30, 90),
            Rgb(0, 0, 0),
            Rgb(7, 7, 7),
        ] {
            let (h, s, v) = c.hsv();
            assert_eq!(Rgb::from_hsv(h, s, v), c);
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("GIGABYTE  X870E (ICE)"), "gigabyte-x870e-ice");
    }
}
