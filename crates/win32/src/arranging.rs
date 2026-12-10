//! Windows' own switches for arranging windows with the mouse: docking them at the edges of a
//! display, sizing them to its height, and taking a maximized one off its edge by its title
//! bar. Read and set with `SystemParametersInfoW`, kept in the user's profile. Windows and
//! apps ask for them; what the dock does with windows it does by its own settings.
//!
//! <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! (`SPI_GETWINARRANGING` and the three it governs)

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDOCKMOVING, SPI_GETDRAGFROMMAXIMIZE, SPI_GETSNAPSIZING, SPI_GETWINARRANGING,
    SPI_SETDOCKMOVING, SPI_SETDRAGFROMMAXIMIZE, SPI_SETSNAPSIZING, SPI_SETWINARRANGING,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// One of the switches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Switch {
    /// All of it; the others count only with this one.
    Arranging,
    /// A window moved to a display's top, left or right edge is docked there.
    DockMoving,
    /// A window dragged to the top or bottom by its border is as high as the display.
    SnapSizing,
    /// A maximized window is restored when it is dragged by its title bar.
    DragFromMaximized,
}

impl Switch {
    pub const ALL: [Switch; 4] = [
        Switch::Arranging,
        Switch::DockMoving,
        Switch::SnapSizing,
        Switch::DragFromMaximized,
    ];

    /// `None` when Windows doesn't say.
    pub fn get(self) -> Option<bool> {
        let action = match self {
            Switch::Arranging => SPI_GETWINARRANGING,
            Switch::DockMoving => SPI_GETDOCKMOVING,
            Switch::SnapSizing => SPI_GETSNAPSIZING,
            Switch::DragFromMaximized => SPI_GETDRAGFROMMAXIMIZE,
        };
        let mut v = windows::core::BOOL::default();
        // SAFETY: each of these writes one BOOL through pvParam.
        unsafe {
            SystemParametersInfoW(
                action,
                0,
                Some((&mut v as *mut windows::core::BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .ok()
        .map(|()| v.as_bool())
    }

    /// Sets it; whether it is so now.
    pub fn set(self, on: bool) -> crate::Result<bool> {
        let action = match self {
            Switch::Arranging => SPI_SETWINARRANGING,
            Switch::DockMoving => SPI_SETDOCKMOVING,
            Switch::SnapSizing => SPI_SETSNAPSIZING,
            Switch::DragFromMaximized => SPI_SETDRAGFROMMAXIMIZE,
        };
        let v = core::ptr::without_provenance_mut(usize::from(on));
        // SAFETY: the documented value is TRUE or FALSE itself, in pvParam (never read
        // through); uiParam says the same.
        unsafe { crate::sysparam::save(action, u32::from(on), Some(v))? };
        Ok(self.get() == Some(on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_says() {
        for s in Switch::ALL {
            assert!(s.get().is_some(), "{s:?}");
        }
    }
}
