//! DPI awareness. CrowShell is per-monitor v2 aware everywhere (spec §3).

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};

pub const BASE_DPI: u32 = 96;

/// Opts the process into per-monitor v2 DPI awareness. Call before creating any window.
/// Fails if awareness was already set (for example by an application manifest).
pub fn enable_per_monitor_v2() -> crate::Result<()> {
    // SAFETY: takes a predefined pseudo-handle constant; no memory is passed.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
}

/// DPI of the primary monitor at logon. Only a starting guess for sizing a new window;
/// use the window's own DPI once it exists.
pub fn system_dpi() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetDpiForSystem() }
}

/// Converts device-independent pixels to physical pixels at `dpi`.
pub fn to_px(dips: f32, dpi: u32) -> i32 {
    (dips * dpi as f32 / BASE_DPI as f32).round() as i32
}

/// Converts physical pixels to device-independent pixels at `dpi`.
pub fn to_dips(px: i32, dpi: u32) -> f32 {
    px as f32 * BASE_DPI as f32 / dpi as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_round_trip_at_common_scales() {
        for dpi in [96, 120, 144, 192, 288, 384] {
            for dips in [0.0f32, 1.0, 12.0, 520.0] {
                let px = to_px(dips, dpi);
                assert!(
                    (to_dips(px, dpi) - dips).abs() <= 0.5,
                    "dpi {dpi} dips {dips}"
                );
            }
        }
        assert_eq!(to_px(100.0, 144), 150);
        assert_eq!(to_dips(300, 192), 150.0);
    }
}
