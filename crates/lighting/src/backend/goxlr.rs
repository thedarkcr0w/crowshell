//! GoXLR mixers through GoXLR Utility's local HTTP interface:
//! <https://github.com/GoXLR-on-Linux/goxlr-utility> (`ipc/src/lib.rs` has the commands).
//!
//! Colors go into the profile that is loaded, which is not saved; giving the lights back loads
//! the profile's colors again.

use std::time::Duration;

use super::{Lights, Result};
use crate::effect::{Effect, Look};
use crate::json::{Json, quote};
use crate::{Info, Kind, Rgb, http, slug};

/// GoXLR and GoXLR Mini.
pub const USB_IDS: [(u16, u16); 2] = [(0x1220, 0x8FE0), (0x1220, 0x8FE4)];
/// GoXLR Utility's default.
const PORT: u16 = 14564;

struct Mixer {
    info: Info,
    serial: String,
    profile: String,
    /// It shows one of its own animations.
    animated: bool,
}

pub fn find() -> Vec<Box<dyn Lights>> {
    http::request(PORT, "GET", "/api/get-devices", "")
        .ok()
        .and_then(|t| Json::parse(&t))
        .map(|j| mixers(&j))
        .unwrap_or_default()
        .into_iter()
        .map(|(serial, profile)| {
            Box::new(Mixer {
                info: Info {
                    id: format!("goxlr-{}", slug(&serial)),
                    name: "GoXLR".into(),
                    kind: Kind::Mixer,
                    lights: vec![0.0],
                    via: "GoXLR Utility",
                    note: "Replaces the colors of its buttons until the profile is loaded again. \
                           Breathing and Wave show as a still color"
                        .into(),
                    windows_too: false,
                    consent: false,
                },
                serial,
                profile,
                animated: false,
            }) as Box<dyn Lights>
        })
        .collect()
}

/// Serial numbers and the profiles loaded.
fn mixers(status: &Json) -> Vec<(String, String)> {
    let Some(m) = status.get("mixers") else {
        return Vec::new();
    };
    m.object()
        .iter()
        .map(|(serial, m)| {
            let profile = m.get("profile_name").and_then(Json::text);
            (serial.clone(), profile.unwrap_or_default().to_string())
        })
        .collect()
}

/// `{"Command":["S2","..."]}`: one command with one text argument for a mixer.
fn command(serial: &str, name: &str, arg: &str) -> String {
    format!(
        "{{\"Command\":[{},{{{}:{}}}]}}",
        quote(serial),
        quote(name),
        quote(arg)
    )
}

impl Mixer {
    fn send(&self, name: &str, arg: &str) -> Result<()> {
        let body = command(&self.serial, name, arg);
        let answer = http::request(PORT, "POST", "/api/command", &body)?;
        match Json::parse(&answer).as_ref().and_then(|j| j.get("Error")) {
            Some(e) => Err(format!("GoXLR Utility: {}", e.text().unwrap_or_default())),
            None => Ok(()),
        }
    }

    fn animate(&mut self, mode: &str) -> Result<()> {
        // Mixers with older firmware have no animations and say so.
        let r = self.send("SetAnimationMode", mode);
        self.animated = mode != "None" && r.is_ok();
        r
    }
}

impl Lights for Mixer {
    fn info(&self) -> &Info {
        &self.info
    }

    fn info_mut(&mut self) -> &mut Info {
        &mut self.info
    }

    fn run(&mut self, look: Look) -> Result<bool> {
        let mode = match look.effect {
            Effect::Cycle => "RetroRainbow",
            Effect::Rainbow if look.brightness < 50 => "RainbowDark",
            Effect::Rainbow => "RainbowBright",
            _ => return Ok(false),
        };
        Ok(self.animate(mode).is_ok())
    }

    fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        if self.animated {
            self.animate("None")?;
        }
        let c = colors.first().copied().unwrap_or_default();
        self.send("SetGlobalColour", c.hex().trim_start_matches('#'))
    }

    fn release(&mut self) -> Result<()> {
        self.animated = false;
        self.send("LoadProfileColours", &self.profile)
    }

    /// Every change sends the mixer all its colors.
    fn frame(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_status() {
        let j = Json::parse(r#"{"config":{},"mixers":{"S2":{"profile_name":"Mine"}}}"#).unwrap();
        assert_eq!(mixers(&j), [("S2".to_string(), "Mine".to_string())]);
        assert!(mixers(&Json::Null).is_empty());
    }

    #[test]
    fn commands() {
        assert_eq!(
            command("S\"2", "SetGlobalColour", "FF0000"),
            r#"{"Command":["S\"2",{"SetGlobalColour":"FF0000"}]}"#
        );
        assert!(Json::parse(&command("a", "b", "c")).is_some());
    }
}
