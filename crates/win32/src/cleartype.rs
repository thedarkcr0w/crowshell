//! How Windows smooths the edges of text: what Windows' ClearType tuner set.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//!   (`SPI_SETFONTSMOOTHING` and its relatives, which programs that draw with GDI follow)
//! - <https://learn.microsoft.com/en-us/dotnet/desktop/wpf/advanced/cleartype-registry-settings>
//!   (the user's values for each display, which programs that draw with DirectWrite follow)

use windows::Win32::UI::WindowsAndMessaging::{
    FE_FONTSMOOTHINGCLEARTYPE, FE_FONTSMOOTHINGORIENTATIONBGR, FE_FONTSMOOTHINGORIENTATIONRGB,
    FE_FONTSMOOTHINGSTANDARD, SPI_GETFONTSMOOTHING, SPI_GETFONTSMOOTHINGCONTRAST,
    SPI_GETFONTSMOOTHINGORIENTATION, SPI_GETFONTSMOOTHINGTYPE, SPI_SETFONTSMOOTHING,
    SPI_SETFONTSMOOTHINGCONTRAST, SPI_SETFONTSMOOTHINGORIENTATION, SPI_SETFONTSMOOTHINGTYPE,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use crate::sysparam;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Look {
    /// Edges are smoothed at all.
    pub smooth: bool,
    /// With the colored parts of each dot.
    pub cleartype: bool,
    /// They are blue, green, red instead of the other way round.
    pub bgr: bool,
    /// 1000 (darker) to 2200 (lighter).
    pub contrast: u32,
}

pub const CONTRAST: core::ops::RangeInclusive<u32> = 1000..=2200;

fn get(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut v = 0u32;
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    // SAFETY: the actions passed here write one 32-bit value through pvParam.
    unsafe { SystemParametersInfoW(action, 0, Some((&mut v as *mut u32).cast()), none) }
        .ok()
        .map(|()| v)
}

pub fn read() -> Look {
    Look {
        smooth: get(SPI_GETFONTSMOOTHING) != Some(0),
        cleartype: get(SPI_GETFONTSMOOTHINGTYPE) == Some(FE_FONTSMOOTHINGCLEARTYPE),
        bgr: get(SPI_GETFONTSMOOTHINGORIENTATION) == Some(FE_FONTSMOOTHINGORIENTATIONBGR),
        contrast: get(SPI_GETFONTSMOOTHINGCONTRAST)
            .unwrap_or(1400)
            .clamp(*CONTRAST.start(), *CONTRAST.end()),
    }
}

/// The stem width (0 to 6) that goes with a contrast, as DirectWrite counts it.
fn stems(contrast: u32) -> u32 {
    let (least, most) = (*CONTRAST.start(), *CONTRAST.end());
    6 - ((contrast.clamp(least, most) - least) * 6 + (most - least) / 2) / (most - least)
}

/// Sets all of it, for what is drawn from now on.
pub fn set(l: &Look) -> crate::Result<()> {
    let number = |v: u32| Some(core::ptr::without_provenance_mut(v as usize));
    let kind = match l.cleartype {
        true => FE_FONTSMOOTHINGCLEARTYPE,
        false => FE_FONTSMOOTHINGSTANDARD,
    };
    let order = match l.bgr {
        true => FE_FONTSMOOTHINGORIENTATIONBGR,
        false => FE_FONTSMOOTHINGORIENTATIONRGB,
    };
    // SAFETY: the first takes its value in uiParam, the others as the pointer's own value, as
    // documented; nothing is read through it.
    unsafe {
        sysparam::save(SPI_SETFONTSMOOTHING, u32::from(l.smooth), None)?;
        sysparam::save(SPI_SETFONTSMOOTHINGTYPE, 0, number(kind))?;
        sysparam::save(SPI_SETFONTSMOOTHINGORIENTATION, 0, number(order))?;
        sysparam::save(SPI_SETFONTSMOOTHINGCONTRAST, 0, number(l.contrast))?;
    }
    for d in crate::display::device_names() {
        let key = format!(
            r"Software\Microsoft\Avalon.Graphics\{}",
            d.trim_start_matches(r"\\.\")
        );
        let level = if l.smooth && l.cleartype { 100 } else { 0 };
        crate::userreg::set_dword(&key, "ClearTypeLevel", level)?;
        crate::userreg::set_dword(&key, "TextContrastLevel", stems(l.contrast))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_it() {
        eprintln!("{:?}", read());
        assert_eq!((stems(1000), stems(1600), stems(2200)), (6, 3, 0));
    }
}
