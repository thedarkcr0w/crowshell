//! The PC's fans: which there are and how each can be read and set ([`backend`]), what each
//! should do ([`config`], [`curve`]), and the process that keeps it so ([`keeper`],
//! [`worker`], `crowshell-settings --fans`).
//!
//! Safety comes first:
//! - A fan nobody asked for is never touched. "Automatic" means that the BIOS or the graphics
//!   driver decides, and is what every fan does at first.
//! - No fan is set below its floor ([`Fan::floor`]); standing still has to be allowed by the
//!   fan itself and by the user.
//! - A curve whose temperature can't be read gives its fans back; a part that gets too hot
//!   ([`Temp::limit`]) has every fan we set run at full speed.
//! - Everything is given back when the worker ends, when the PC goes to sleep and when the
//!   user signs out. What a fan did before is written down ([`ledger`]) before it is set the
//!   first time, so another process can give it back if the worker could not.
//! - No kernel driver comes with CrowShell or is installed by it.

#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

pub mod backend;
pub mod config;
pub mod curve;
pub mod keeper;
pub mod ledger;
pub mod worker;

pub use config::{Config, Group, Plan};
pub use curve::{Curve, Response};

/// No fan is set slower than this, in percent.
pub const FLOOR: u8 = 25;
/// A processor's fan.
const CPU_FLOOR: u8 = 30;
/// A pump, whose water stands still when it does.
const PUMP_FLOOR: u8 = 60;

/// Whether a fan can be set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Can {
    Yes,
    /// Only an administrator may.
    Admin,
    /// Only read, and why.
    No(String),
}

/// A fan, or a header a fan may be connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fan {
    /// Stays the same from start to start; names the fan in the settings file.
    pub id: String,
    pub name: String,
    /// Who reads it: "NVIDIA's driver".
    pub via: &'static str,
    pub can: Can,
    /// The slowest it is set to, in percent.
    pub floor: u8,
    /// It may be stopped altogether.
    pub may_stop: bool,
}

/// The floor of a fan with this name.
pub fn floor_of(name: &str) -> u8 {
    let n = name.to_lowercase();
    // What is at the header for a second processor fan is often a water cooler's pump.
    if n.contains("pump") || n.contains("aio") || n.contains("cpu opt") {
        PUMP_FLOOR
    } else if n.contains("cpu") {
        CPU_FLOOR
    } else {
        FLOOR
    }
}

/// What a fan is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    pub rpm: Option<u32>,
    pub percent: Option<u8>,
    /// Its speed is set, by us or someone else; `false`: the BIOS or driver decides.
    pub manual: Option<bool>,
}

/// A temperature a curve can follow.
#[derive(Clone, Debug, PartialEq)]
pub struct Temp {
    pub id: String,
    pub name: String,
    /// `None`: it can't be read now.
    pub value: Option<f32>,
    /// Hotter than this, all fans that are set go to full speed.
    pub limit: Option<f32>,
}

/// What can be believed to be a temperature inside a PC.
pub fn plausible(t: f32) -> Option<f32> {
    (t.is_finite() && (1.0..=125.0).contains(&t)).then_some(t)
}

/// What a fan of every kind is doing, and all temperatures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// As many as [`backend::Backend::fans`].
    pub fans: Vec<Now>,
    pub temps: Vec<Temp>,
}

/// Something that would make more fans readable or settable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    pub title: String,
    pub text: String,
    /// A page that helps: label and address.
    pub help: Option<(&'static str, &'static str)>,
}

/// Letters and digits of a name, lower case, joined with dashes.
pub fn slug(s: &str) -> String {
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

/// The folder CrowShell keeps its files in.
pub(crate) fn folder() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrowShell"))
}

/// Writes a file whole: then renames, so a crash never leaves half of one.
pub(crate) fn write(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let mut f = std::fs::File::create(&name)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&name, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floors_and_names() {
        assert_eq!(floor_of("System Fan #5 / Pump"), PUMP_FLOOR);
        assert_eq!(floor_of("CPU Optional Fan"), PUMP_FLOOR);
        assert_eq!(floor_of("CPU Fan"), CPU_FLOOR);
        assert_eq!(floor_of("System Fan #1"), FLOOR);
        assert_eq!(slug("/lpc/it8696e/0/fan/1"), "lpc-it8696e-0-fan-1");
        assert_eq!(plausible(54.0), Some(54.0));
        for odd in [-55.0, 0.0, 127.0, 255.0, f32::NAN] {
            assert_eq!(plausible(odd), None);
        }
    }
}
