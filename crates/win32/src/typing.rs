//! Keyboard layouts, and typing for the user: what the on-screen keyboard is made of.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-tounicodeex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-mapvirtualkeyexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getkeyboardlayout>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput>
//! - <https://learn.microsoft.com/en-us/windows/win32/inputdev/about-keyboard-input#scan-codes>

use windows::Win32::Globalization::LCIDToLocaleName;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardLayoutList, HKL, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
    MAPVK_VK_TO_VSC_EX, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, SendInput, ToUnicodeEx, VIRTUAL_KEY,
    VK_CAPITAL, VK_NUMLOCK,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// A key of a keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    /// By where it is: its scan code, and whether it is an extended one (E0). What it types
    /// is up to the layout of the window in front.
    At(u16, bool),
    /// By what it is (a virtual-key code), wherever the layout has it.
    Is(u16),
}

impl Press {
    pub const SHIFT: Press = Press::At(0x2A, false);
    pub const CTRL: Press = Press::At(0x1D, false);
    pub const ALT: Press = Press::At(0x38, false);
    pub const ALT_GR: Press = Press::At(0x38, true);
    pub const WIN: Press = Press::At(0x5B, true);

    fn input(self, up: bool) -> INPUT {
        let mut flags = if up {
            KEYEVENTF_KEYUP
        } else {
            KEYBD_EVENT_FLAGS(0)
        };
        let (vk, scan) = match self {
            Press::At(scan, extended) => {
                flags |= KEYEVENTF_SCANCODE;
                if extended {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                (0, scan)
            }
            Press::Is(vk) => {
                // SAFETY: a plain query of this thread's layout.
                let scan = unsafe { MapVirtualKeyExW(vk.into(), MAPVK_VK_TO_VSC_EX, None) };
                (vk, (scan & 0xFF) as u16)
            }
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
}

/// What goes down and up for a key with others held: `(which, up)`.
fn order(held: &[Press], key: Option<Press>) -> Vec<(Press, bool)> {
    let mut v: Vec<(Press, bool)> = held.iter().map(|p| (*p, false)).collect();
    v.extend(key.iter().map(|p| (*p, false)));
    v.extend(key.iter().map(|p| (*p, true)));
    v.extend(held.iter().rev().map(|p| (*p, true)));
    v
}

/// Presses `key` (or nothing) and lets go of it, with `held` held meanwhile. All of it goes
/// in at once, so no key is ever left down. Windows drops what is meant for a window with
/// administrator rights when this process has none; nothing here works around that.
pub fn tap(held: &[Press], key: Option<Press>) {
    let keys: Vec<INPUT> = order(held, key)
        .into_iter()
        .map(|(p, up)| p.input(up))
        .collect();
    if keys.is_empty() {
        return;
    }
    // SAFETY: a slice of complete INPUT records.
    unsafe {
        SendInput(&keys, size_of::<INPUT>() as i32);
    }
}

pub fn caps_lock() -> bool {
    // SAFETY: a plain query; the low bit is the lock.
    unsafe { GetKeyState(VK_CAPITAL.0.into()) & 1 != 0 }
}

pub fn num_lock() -> bool {
    // SAFETY: as above.
    unsafe { GetKeyState(VK_NUMLOCK.0.into()) & 1 != 0 }
}

/// What is held with a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct With {
    pub shift: bool,
    pub alt_gr: bool,
    pub caps: bool,
}

/// The layouts there are to type with.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getkeyboardlayoutlist>
pub fn installed() -> Vec<Layout> {
    let mut v = [HKL::default(); 32];
    // SAFETY: the array's length travels with it.
    let n = unsafe { GetKeyboardLayoutList(Some(&mut v)) };
    v.iter()
        .take(n.max(0) as usize)
        .map(|h| Layout(*h))
        .collect()
}

/// A keyboard layout.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Layout(HKL);

impl Layout {
    /// The layout of the window in front, which is where typing goes.
    pub fn current() -> Self {
        // SAFETY: plain queries; with no window in front it is this thread's.
        unsafe {
            let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            Self(GetKeyboardLayout(thread))
        }
    }

    /// Asks the app of a window to type with it, as Windows' own switcher does.
    /// <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-inputlangchangerequest>
    pub fn ask(self, h: crate::Hwnd) {
        use windows::Win32::UI::WindowsAndMessaging::WM_INPUTLANGCHANGEREQUEST;
        h.post(WM_INPUTLANGCHANGEREQUEST, 0, self.0.0 as isize);
    }

    /// The language it types, such as "en-US".
    pub fn language(self) -> String {
        let id = self.0.0 as usize as u32 & 0xFFFF;
        let mut b = [0u16; 85];
        // SAFETY: the buffer's size is passed with it.
        let n = unsafe { LCIDToLocaleName(id, Some(&mut b), 0) };
        String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize])
    }

    /// What the key at scan code `scan` types, and whether it is a dead key (an accent that
    /// waits for its letter); `None` when nothing.
    pub fn types(self, scan: u16, with: With) -> Option<(String, bool)> {
        let mut state = [0u8; 256];
        if with.shift {
            state[0x10] = 0x80;
        }
        if with.alt_gr {
            state[0x11] = 0x80;
            state[0x12] = 0x80;
        }
        if with.caps {
            state[0x14] = 1;
        }
        let mut b = [0u16; 8];
        // Without touching what the keyboard driver remembers (dead keys).
        const LEAVE_STATE: u32 = 4;
        // SAFETY: plain queries; the buffers outlive the calls and their sizes are passed.
        let n = unsafe {
            let vk = MapVirtualKeyExW(scan.into(), MAPVK_VSC_TO_VK_EX, Some(self.0));
            if vk == 0 {
                return None;
            }
            ToUnicodeEx(vk, scan.into(), &state, &mut b, LEAVE_STATE, Some(self.0))
        };
        let len = match n {
            0 => return None,
            n if n < 0 => 1,
            n => n as usize,
        };
        let s = String::from_utf16_lossy(&b[..len.min(b.len())]);
        (!s.is_empty() && !s.chars().all(char::is_control)).then_some((s, n < 0))
    }

    /// The right Alt key types characters of its own (AltGr).
    pub fn alt_gr(self) -> bool {
        let with = With {
            alt_gr: true,
            ..Default::default()
        };
        LETTERS.iter().any(|s| self.types(*s, with).is_some())
    }

    /// There is a key between the left Shift and the next letter that types something no
    /// other key does (the layouts of most of Europe).
    pub fn extra_key(self) -> bool {
        let Some((s, _)) = self.types(0x56, With::default()) else {
            return false;
        };
        !LETTERS
            .iter()
            .any(|k| self.types(*k, With::default()).is_some_and(|(t, _)| t == s))
    }
}

/// Scan codes of the keys that type something, but for the space bar and the extra key.
const LETTERS: [u16; 47] = [
    0x29, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x10, 0x11, 0x12,
    0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x2B, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23,
    0x24, 0x25, 0x26, 0x27, 0x28, 0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_let_go() {
        let a = Press::At(0x1E, false);
        let v = order(&[Press::CTRL, Press::SHIFT], Some(a));
        assert_eq!(
            v,
            [
                (Press::CTRL, false),
                (Press::SHIFT, false),
                (a, false),
                (a, true),
                (Press::SHIFT, true),
                (Press::CTRL, true),
            ]
        );
        assert_eq!(
            order(&[Press::WIN], None),
            [(Press::WIN, false), (Press::WIN, true)]
        );
        assert!(order(&[], None).is_empty());
    }

    #[test]
    fn layouts_answer() {
        // Any layout has digits or letters somewhere, and the space bar.
        let l = Layout::current();
        let n = LETTERS
            .iter()
            .filter(|s| l.types(**s, With::default()).is_some())
            .count();
        assert!(n > 30, "{n}");
        assert!(!l.language().is_empty());
    }
}
