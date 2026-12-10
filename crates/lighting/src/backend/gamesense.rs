//! SteelSeries devices through the GameSense SDK's local service, which SteelSeries GG brings:
//! <https://github.com/SteelSeries/gamesense-sdk>
//!
//! The service does not say which devices there are, so all of them are one here.

use std::time::Duration;

use super::{Lights, Result};
use crate::json::Json;
use crate::{Info, Kind, Rgb, http};

/// SteelSeries' USB vendor id.
pub const VENDOR: u16 = 0x1038;
/// "It is deactivated when no events have been received within 15 seconds."
const KEEP: Duration = Duration::from_secs(7);

const GAME: &str = r#"{"game":"CROWSHELL"}"#;
const ABOUT: &str =
    r#"{"game":"CROWSHELL","game_display_name":"CrowShell","developer":"CrowShell"}"#;
/// Kinds of devices and their zones.
const ZONES: [(&str, &[&str]); 4] = [
    (
        "keyboard",
        &[
            "function-keys",
            "main-keyboard",
            "keypad",
            "number-keys",
            "macro-keys",
        ],
    ),
    ("mouse", &["wheel", "logo", "base"]),
    ("headset", &["earcups"]),
    (
        "rgb-zoned-device",
        &[
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
            "eleven", "twelve",
        ],
    ),
];

struct SteelSeries {
    info: Info,
    port: u16,
    bound: bool,
    /// Goes up with every event: one whose value stays the same may be ignored.
    value: u32,
}

pub fn find() -> Vec<Box<dyn Lights>> {
    let Some(port) = port() else {
        return Vec::new();
    };
    if http::connect(port).is_err() {
        return Vec::new();
    }
    vec![Box::new(SteelSeries {
        info: Info {
            id: "steelseries".into(),
            name: "SteelSeries devices".into(),
            kind: Kind::Keyboard,
            lights: vec![0.0],
            via: "SteelSeries GG",
            note: "All SteelSeries devices together".into(),
            windows_too: false,
            consent: false,
        },
        port,
        bound: false,
        value: 0,
    })]
}

fn port() -> Option<u16> {
    let dir = std::env::var_os("ProgramData")?;
    let file = std::path::Path::new(&dir)
        .join("SteelSeries")
        .join("SteelSeries Engine 3")
        .join("coreProps.json");
    port_in(&std::fs::read_to_string(file).ok()?)
}

/// The port in `{"address":"127.0.0.1:51248"}`.
fn port_in(props: &str) -> Option<u16> {
    let j = Json::parse(props)?;
    let (_, port) = j.get("address")?.text()?.rsplit_once(':')?;
    port.parse().ok()
}

/// Has every zone show the color that comes with the event.
fn binding() -> String {
    let handlers: Vec<String> = ZONES
        .iter()
        .flat_map(|(d, zones)| zones.iter().map(move |z| (d, z)))
        .map(|(d, z)| {
            format!(
                r#"{{"device-type":"{d}","zone":"{z}","mode":"context-color","context-frame-key":"color"}}"#
            )
        })
        .collect();
    format!(
        r#"{{"game":"CROWSHELL","event":"COLOR","value_optional":true,"handlers":[{}]}}"#,
        handlers.join(",")
    )
}

fn event(value: u32, c: Rgb) -> String {
    format!(
        r#"{{"game":"CROWSHELL","event":"COLOR","data":{{"value":{},"frame":{{"color":{{"red":{},"green":{},"blue":{}}}}}}}}}"#,
        value % 100 + 1,
        c.0,
        c.1,
        c.2
    )
}

impl SteelSeries {
    fn post(&self, path: &str, body: &str) -> Result<()> {
        http::request(self.port, "POST", path, body).map(|_| ())
    }
}

impl Lights for SteelSeries {
    fn info(&self) -> &Info {
        &self.info
    }

    fn info_mut(&mut self) -> &mut Info {
        &mut self.info
    }

    fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        if !self.bound {
            self.post("/game_metadata", ABOUT)?;
            self.post("/bind_game_event", &binding())?;
            self.bound = true;
        }
        self.value += 1;
        let c = colors.first().copied().unwrap_or_default();
        self.post("/game_event", &event(self.value, c))
    }

    fn release(&mut self) -> Result<()> {
        self.post("/stop_game", GAME)
    }

    fn frame(&self) -> Option<Duration> {
        Some(Duration::from_millis(100))
    }

    fn keep_every(&self) -> Option<Duration> {
        Some(KEEP)
    }

    fn keep(&mut self) -> Result<()> {
        self.post("/game_heartbeat", GAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        assert_eq!(port_in(r#"{"address":"127.0.0.1:51248"}"#), Some(51248));
        assert_eq!(port_in("{}"), None);
    }

    #[test]
    fn bodies_are_json() {
        for b in [GAME, ABOUT, &binding(), &event(7, Rgb(1, 2, 3))] {
            assert!(Json::parse(b).is_some(), "{b}");
        }
        assert!(event(7, Rgb(1, 2, 3)).contains(r#""value":8"#));
        assert!(event(u32::MAX - 1, Rgb(1, 2, 3)).contains(r#""red":1,"green":2,"blue":3"#));
    }
}
