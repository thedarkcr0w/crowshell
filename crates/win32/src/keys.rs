//! A key as a console wants to know it: everything there is to a `WM_KEYDOWN` or `WM_KEYUP`.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input#keystroke-message-flags>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-tounicodeex>
//! - <https://learn.microsoft.com/en-us/windows/console/key-event-record-str>

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardState, ToUnicodeEx, VIRTUAL_KEY, VK_CAPITAL,
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_MENU, VK_NUMLOCK, VK_RCONTROL, VK_RMENU, VK_SCROLL,
    VK_SHIFT,
};

use crate::Msg;

/// What typing a key gives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gives {
    Nothing,
    /// One UTF-16 unit, perhaps a control character.
    Char(u16),
    /// An accent that waits for its letter, or more than one unit: `WM_CHAR` will tell.
    Later,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    pub vk: u16,
    pub scan: u16,
    pub down: bool,
    pub repeat: u16,
    /// Shift, Ctrl, Alt and the locks, as consoles number them (`dwControlKeyState`).
    pub state: u32,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The right Alt key of keyboards where it makes characters.
    pub alt_gr: bool,
}

const RIGHT_ALT: u32 = 0x1;
const LEFT_ALT: u32 = 0x2;
const RIGHT_CTRL: u32 = 0x4;
const LEFT_CTRL: u32 = 0x8;
const SHIFT: u32 = 0x10;
const NUM_LOCK: u32 = 0x20;
const SCROLL_LOCK: u32 = 0x40;
const CAPS_LOCK: u32 = 0x80;
const ENHANCED: u32 = 0x100;

impl Key {
    /// The key of a keyboard message that is being handled.
    pub fn of(m: &Msg) -> Self {
        // SAFETY: plain queries with no pointers.
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        // SAFETY: as above.
        let on = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } & 1 != 0;
        let l = m.lparam as u32;
        let mut state = 0;
        for (is, flag) in [
            (down(VK_RMENU), RIGHT_ALT),
            (down(VK_LMENU), LEFT_ALT),
            (down(VK_RCONTROL), RIGHT_CTRL),
            (down(VK_LCONTROL), LEFT_CTRL),
            (down(VK_SHIFT), SHIFT),
            (on(VK_NUMLOCK), NUM_LOCK),
            (on(VK_SCROLL), SCROLL_LOCK),
            (on(VK_CAPITAL), CAPS_LOCK),
            (l & (1 << 24) != 0, ENHANCED),
        ] {
            if is {
                state |= flag;
            }
        }
        Self {
            vk: m.vkey(),
            scan: (l >> 16 & 0xFF) as u16,
            down: l & (1 << 31) == 0,
            repeat: (l & 0xFFFF) as u16,
            state,
            shift: down(VK_SHIFT),
            ctrl: down(VK_CONTROL),
            alt: down(VK_MENU),
            alt_gr: down(VK_RMENU) && down(VK_LCONTROL),
        }
    }

    /// The character the key makes with the others that are down. Doesn't change what the
    /// next key makes.
    pub fn gives(&self) -> Gives {
        let mut keys = [0u8; 256];
        let mut buf = [0u16; 8];
        // Windows 10 1607: the state of the keyboard stays as it is.
        const KEEP: u32 = 1 << 2;
        // SAFETY: the buffers outlive the calls.
        let n = unsafe {
            if GetKeyboardState(&mut keys).is_err() {
                return Gives::Later;
            }
            ToUnicodeEx(
                u32::from(self.vk),
                u32::from(self.scan),
                &keys,
                &mut buf,
                KEEP,
                Some(GetKeyboardLayout(0)),
            )
        };
        match n {
            0 => Gives::Nothing,
            1 => Gives::Char(buf[0]),
            _ => Gives::Later,
        }
    }
}
