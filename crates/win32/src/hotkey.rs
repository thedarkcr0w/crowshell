//! System-wide hotkeys (`RegisterHotKey`), delivered to a window as `WM_HOTKEY`.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

use crate::Win;

/// A registered hotkey; unregistered on drop. Drop it while the window still exists.
pub struct HotKey {
    win: Win,
    id: i32,
}

/// Modifier set for [`HotKey::register`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl HotKey {
    /// Registers `mods` + virtual key `vk` (for example `b'R' as u32`) for `win` with `id`.
    /// Fails if another program already owns the combination.
    pub fn register(win: Win, id: i32, mods: Mods, vk: u32) -> crate::Result<Self> {
        Self::register_as(win, id, mods, vk, false)
    }

    /// The same for a key that counts again and again while it is held.
    pub fn register_repeating(win: Win, id: i32, vk: u32) -> crate::Result<Self> {
        Self::register_as(win, id, Mods::default(), vk, true)
    }

    fn register_as(win: Win, id: i32, mods: Mods, vk: u32, repeats: bool) -> crate::Result<Self> {
        let mut m = match repeats {
            true => HOT_KEY_MODIFIERS(0),
            false => MOD_NOREPEAT,
        };
        if mods.ctrl {
            m |= MOD_CONTROL;
        }
        if mods.alt {
            m |= MOD_ALT;
        }
        if mods.shift {
            m |= MOD_SHIFT;
        }
        if mods.win {
            m |= MOD_WIN;
        }
        // SAFETY: our own window; plain values.
        unsafe { RegisterHotKey(Some(win.hwnd().raw()), id, HOT_KEY_MODIFIERS(m.0), vk)? };
        Ok(Self { win, id })
    }
}

impl HotKey {
    /// What it arrives as (`WM_HOTKEY`).
    pub fn id(&self) -> i32 {
        self.id
    }
}

impl Drop for HotKey {
    fn drop(&mut self) {
        // SAFETY: unregisters what `register` registered; harmless if already gone.
        let _ = unsafe { UnregisterHotKey(Some(self.win.hwnd().raw()), self.id) };
    }
}
