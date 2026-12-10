//! Warmer colors in the evening, through each display's gamma ramp. Windows' own Night light
//! has no documented API; the ramp is the documented way to tint a display. It does not act
//! on displays in HDR, and Windows refuses strong tints (the ramp may not stray too far from
//! a straight line), so the warmest setting is about 3400 K.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-setdevicegammaramp>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-createdcw>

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

/// Tints every display: 0 is none, 1 the warmest. Returns how many displays took it, and how
/// many there are.
pub fn set(strength: f32) -> (usize, usize) {
    let ramp = ramp(strength);
    let devices = crate::display::device_names();
    let done = devices.iter().filter(|d| set_one(d, &ramp)).count();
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
    fn spans_go_past_midnight() {
        let night = (21 * 60, 7 * 60);
        assert!(in_span(22 * 60, night) && in_span(0, night) && in_span(6 * 60 + 59, night));
        assert!(!in_span(7 * 60, night) && !in_span(12 * 60, night));
        assert!(in_span(60, (0, 120)) && !in_span(120, (0, 120)));
    }
}
