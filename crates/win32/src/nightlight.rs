//! Warmer colors in the evening, and a display's colors as the user calibrated them (Settings >
//! Display), through each display's gamma ramp. Windows' own Night light
//! has no documented API; the ramp is the documented way to tint a display. It does not act
//! on displays in HDR, and Windows refuses strong tints (the ramp may not stray too far from
//! a straight line), so the warmest setting is about 3400 K.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-setdevicegammaramp>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-createdcw>

use std::sync::Mutex;

use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC};
use windows::Win32::UI::ColorSystem::SetDeviceGammaRamp;
use windows::core::PCWSTR;

const DAYLIGHT: f32 = 6500.0;
const WARMEST: f32 = 3400.0;
/// No channel is dimmed below this: Windows refuses such ramps.
const FLOOR: f32 = 0.53;

type Ramp = [[u16; 256]; 3];

/// Red, green and blue factors of a black body at `kelvin` (Tanner Helland's fit), relative
/// to daylight.
fn tint(kelvin: f32) -> [f32; 3] {
    let t = kelvin / 100.0;
    let green = (99.470_8 * t.ln() - 161.119_57) / 255.0;
    let blue = (138.517_73 * (t - 10.0).max(1.0).ln() - 305.044_8) / 255.0;
    [1.0, green.clamp(FLOOR, 1.0), blue.clamp(FLOOR, 1.0)]
}

/// The ramp for a strength of 0 (unchanged) to 1 (warmest).
fn ramp(strength: f32) -> Ramp {
    let s = strength.clamp(0.0, 1.0);
    let k = DAYLIGHT + (WARMEST - DAYLIGHT) * s;
    // Exactly straight at zero.
    let factors = if s == 0.0 { [1.0; 3] } else { tint(k) };
    factors.map(|f| core::array::from_fn(|i| (i as f32 * 257.0 * f).round().min(65535.0) as u16))
}

/// How a display's colors are corrected.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colors {
    /// Over 1: the middle is lighter.
    pub gamma: f32,
    /// Added to everything, 0 for nothing.
    pub brightness: f32,
    /// 1 for as it is.
    pub contrast: f32,
    /// How much of red, green and blue there is, 1 for all.
    pub gains: [f32; 3],
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            gamma: 1.0,
            brightness: 0.0,
            contrast: 1.0,
            gains: [1.0; 3],
        }
    }
}

/// The corrected ramp, with the evening's tint on top, within what Windows takes.
fn corrected(c: &Colors, strength: f32) -> Ramp {
    let tint = ramp(strength);
    core::array::from_fn(|channel| {
        core::array::from_fn(|i| {
            let x = i as f32 / 255.0;
            let y = x.powf(1.0 / c.gamma.clamp(0.2, 5.0));
            let y = (y - 0.5) * c.contrast + 0.5 + c.brightness;
            let y = y.clamp(0.0, 1.0) * c.gains[channel].clamp(0.0, 1.0);
            let straight = i as f32 * 257.0;
            let tinted = match i {
                0 => y * 65535.0,
                _ => y * 65535.0 * f32::from(tint[channel][i]) / straight,
            };
            // Windows refuses a ramp that strays half the range from the straight line.
            let room = 32_000.0;
            tinted
                .clamp((straight - room).max(0.0), (straight + room).min(65535.0))
                .round() as u16
        })
    })
}

/// The displays' corrections, by the name that stays ([`crate::monitor::devices`]).
static COLORS: Mutex<Vec<(String, Colors)>> = Mutex::new(Vec::new());

/// Corrects displays from the next [`set`] on; whether that changes anything.
pub fn correct(colors: Vec<(String, Colors)>) -> bool {
    let Ok(mut now) = COLORS.lock() else {
        return false;
    };
    let changes = *now != colors;
    *now = colors;
    changes
}

/// Some display is corrected.
pub fn corrects() -> bool {
    COLORS.lock().is_ok_and(|c| !c.is_empty())
}

/// Tints every display: 0 is none, 1 the warmest; with the corrections of [`correct`].
/// Returns how many displays took it, and how many there are.
pub fn set(strength: f32) -> (usize, usize) {
    let plain = ramp(strength);
    let devices = crate::display::device_names();
    let colors = COLORS.lock().map(|c| c.clone()).unwrap_or_default();
    let names = match colors.is_empty() {
        true => Vec::new(),
        false => crate::monitor::devices(),
    };
    let ramp_of = |device: &String| {
        let name = names.iter().find(|n| n.1 == *device);
        let c = name.and_then(|n| colors.iter().find(|c| c.0 == n.0));
        c.map_or(plain, |c| corrected(&c.1, strength))
    };
    let done = devices.iter().filter(|d| set_one(d, &ramp_of(d))).count();
    (done, devices.len())
}

fn set_one(device: &str, ramp: &Ramp) -> bool {
    let w = crate::wide(device);
    // SAFETY: NUL-terminated device name; the ramp is three arrays of 256 words as documented
    // and outlives the call; the device context is ours and deleted once.
    unsafe {
        let dc = CreateDCW(PCWSTR::null(), PCWSTR(w.as_ptr()), PCWSTR::null(), None);
        if dc.is_invalid() {
            return false;
        }
        let ok = SetDeviceGammaRamp(dc, (ramp as *const Ramp).cast()).as_bool();
        let _ = DeleteDC(dc);
        ok
    }
}

/// Whether `now` (minutes after midnight) is in the span, which may go past midnight.
pub fn in_span(now: u16, (from, to): (u16, u16)) -> bool {
    if from <= to {
        (from..to).contains(&now)
    } else {
        now >= from || now < to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_a_straight_line() {
        let r = ramp(0.0);
        for c in r {
            assert_eq!((c[0], c[128], c[255]), (0, 128 * 257, 65535));
        }
    }

    #[test]
    fn warmer_dims_blue_then_green() {
        let (mild, warm) = (ramp(0.3), ramp(1.0));
        for r in [mild, warm] {
            assert_eq!(r[0][255], 65535);
            assert!(r[2][255] < r[1][255] && r[1][255] < r[0][255]);
            // Within what Windows accepts: at least half of the straight line.
            assert!((0..256).all(|i| r[2][i] as u32 * 2 >= i as u32 * 257));
        }
        assert!(warm[2][255] < mild[2][255]);
    }

    #[test]
    fn corrections_stay_within_what_windows_takes() {
        // Nothing to correct is the tint alone.
        for s in [0.0, 0.5, 1.0] {
            let (a, b) = (corrected(&Colors::default(), s), ramp(s));
            for c in 0..3 {
                assert!((0..256).all(|i| a[c][i].abs_diff(b[c][i]) < 800), "{s} {c}");
            }
        }
        let wild = Colors {
            gamma: 0.4,
            brightness: 0.3,
            contrast: 2.0,
            gains: [1.0, 0.2, 0.5],
        };
        for r in corrected(&wild, 1.0) {
            assert!((0..256).all(|i| (i32::from(r[i]) - i as i32 * 257).abs() <= 32_000));
            assert!(r.windows(2).all(|w| w[0] <= w[1]));
        }
        let light = Colors {
            gamma: 1.5,
            ..Default::default()
        };
        assert!(corrected(&light, 0.0)[0][128] > ramp(0.0)[0][128]);
    }

    #[test]
    fn spans_go_past_midnight() {
        let night = (21 * 60, 7 * 60);
        assert!(in_span(22 * 60, night) && in_span(0, night) && in_span(6 * 60 + 59, night));
        assert!(!in_span(7 * 60, night) && !in_span(12 * 60, night));
        assert!(in_span(60, (0, 120)) && !in_span(120, (0, 120)));
    }
}
