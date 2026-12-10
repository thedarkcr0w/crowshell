//! The displays' colors as the user calibrated them (Settings > Display): what the settings
//! file has of them, as `crow_win32::nightlight` takes it.

use crow_config::{ScreenColors, Settings};
use crow_win32::nightlight::Colors;

pub fn colors(s: &Settings) -> Vec<(String, Colors)> {
    let all = s.screen_colors.iter().filter(|c| !c.plain());
    all.map(|c| (c.display.clone(), one(c))).collect()
}

fn one(c: &ScreenColors) -> Colors {
    let part = |p: u8| f32::from(p) / 100.0;
    Colors {
        gamma: part(c.gamma),
        brightness: f32::from(c.brightness) / 100.0,
        contrast: part(c.contrast),
        gains: c.gains.map(part),
    }
}
