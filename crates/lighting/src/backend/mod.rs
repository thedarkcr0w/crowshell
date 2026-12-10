//! The ways to control lights, tried in this order; a device found by an earlier one is left
//! out of the later ones.
//!
//! 1. [`lamparray`]: the HID lighting standard, spoken to the device itself.
//! 2. [`openrgb`]: OpenRGB, when the user runs it with its SDK server on.
//! 3. [`goxlr`], [`chroma`], [`gamesense`]: GoXLR Utility, Razer Chroma, SteelSeries GG, when
//!    they run and one of their devices is connected.
//! 4. [`cards`]: the graphics card itself, when the user said yes to it.

pub mod cards;
pub mod chroma;
mod ene;
pub mod gamesense;
pub mod goxlr;
pub mod lamparray;
pub mod openrgb;

use std::time::Duration;

use crow_win32::hid;

use crate::effect::Look;
use crate::{Info, Rgb};

pub type Result<T> = std::result::Result<T, String>;

/// A device's lights. Making one only reads; the first [`Lights::show`] (or
/// [`Lights::run`]) takes them over.
pub trait Lights {
    fn info(&self) -> &Info;
    fn info_mut(&mut self) -> &mut Info;

    /// Gets ready to show something, which may tell how many lights it has.
    fn prepare(&mut self) -> Result<()> {
        Ok(())
    }

    /// Has the device show a moving effect by itself, which costs nothing; `false`: it can't.
    fn run(&mut self, _look: Look) -> Result<bool> {
        Ok(false)
    }

    /// One color for each of the device's lights.
    fn show(&mut self, colors: &[Rgb]) -> Result<()>;

    /// Gives the lights back to whoever had them.
    fn release(&mut self) -> Result<()>;

    /// The shortest time between two [`Lights::show`]s of a moving effect; `None`: it is too
    /// slow for those, and shows a still color instead.
    fn frame(&self) -> Option<Duration> {
        Some(Duration::from_millis(33))
    }

    /// How often it wants to hear [`Lights::keep`] while it is shown something.
    fn keep_every(&self) -> Option<Duration> {
        None
    }

    fn keep(&mut self) -> Result<()> {
        Ok(())
    }
}

/// The programs that run, in lower case.
pub fn running() -> Vec<String> {
    crow_win32::procs::snapshot()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.exe.to_ascii_lowercase())
        .collect()
}

/// The devices whose lights can be controlled now. Reads only.
pub fn find() -> Vec<Box<dyn Lights>> {
    let connected = hid::devices();
    let usb = hid::usb_ids();
    let running = running();
    let runs = |exe: &str| running.iter().any(|r| r == exe);
    let from = |vendor: u16| connected.iter().any(|d| d.vendor == vendor);

    let mut out = lamparray::find(&connected);
    if runs("openrgb.exe") {
        let have: Vec<(u16, u16)> = connected
            .iter()
            .filter(|d| crow_win32::lamparray::is_one(d))
            .map(|d| (d.vendor, d.product))
            .collect();
        out.extend(openrgb::find(&have));
    }
    if usb.iter().any(|id| goxlr::USB_IDS.contains(id)) && runs("goxlr-daemon.exe") {
        out.extend(goxlr::find());
    }
    if from(chroma::VENDOR) {
        out.extend(chroma::find());
    }
    if from(gamesense::VENDOR) {
        out.extend(gamesense::find());
    }
    out.extend(cards::find(&running));
    // Two devices of one sort need names of their own in the settings file.
    let mut seen: Vec<String> = Vec::new();
    for l in &mut out {
        let id = l.info().id.clone();
        let n = seen.iter().filter(|s| **s == id).count();
        seen.push(id);
        if n > 0 {
            let i = l.info_mut();
            i.id = format!("{}-{}", i.id, n + 1);
        }
    }
    out
}
