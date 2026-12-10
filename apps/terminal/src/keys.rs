//! What programs are told of keys and the mouse (pure).

use crate::vt::{Modes, Mouse};

/// Shift, Alt and Ctrl.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// VT input for a key that does not produce a character (arrows, function keys), with the
/// xterm modifier encoding.
pub fn sequence(vk: u16, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let m = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let letter = |l: char| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{l}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{l}").into_bytes()
        } else {
            format!("\x1b[{l}").into_bytes()
        })
    };
    let tilde = |n: u8| {
        Some(if m > 1 {
            format!("\x1b[{n};{m}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        })
    };
    let ss3 = |l: char| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{l}").into_bytes()
        } else {
            format!("\x1bO{l}").into_bytes()
        })
    };
    match vk {
        0x26 => letter('A'),
        0x28 => letter('B'),
        0x27 => letter('C'),
        0x25 => letter('D'),
        0x24 => letter('H'),
        0x23 => letter('F'),
        0x2D => tilde(2),
        0x2E => tilde(3),
        0x21 => tilde(5),
        0x22 => tilde(6),
        0x70 => ss3('P'),
        0x71 => ss3('Q'),
        0x72 => ss3('R'),
        0x73 => ss3('S'),
        0x74 => tilde(15),
        0x75 => tilde(17),
        0x76 => tilde(18),
        0x77 => tilde(19),
        0x78 => tilde(20),
        0x79 => tilde(21),
        0x7A => tilde(23),
        0x7B => tilde(24),
        _ => None,
    }
}

/// A key event as ConPTY asks for it (`CSI ? 9001 h`):
/// <https://github.com/microsoft/terminal/blob/main/doc/specs/%234999%20-%20Improved%20keyboard%20handling%20in%20Conpty.md>
pub fn win32(vk: u16, scan: u16, unit: u16, down: bool, state: u32, repeat: u16) -> Vec<u8> {
    format!(
        "\x1b[{vk};{scan};{unit};{};{state};{repeat}_",
        u8::from(down)
    )
    .into_bytes()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseEvent {
    /// 0 left, 1 middle, 2 right.
    Down(u8),
    Up(u8),
    /// And the button that is down.
    Move(Option<u8>),
    /// Towards the user?
    Wheel(bool),
}

/// What is told of the mouse at a column and row (from 0); `None`: the program does not want
/// to know.
pub fn mouse(
    ev: MouseEvent,
    (col, row): (usize, usize),
    mods: Mods,
    modes: &Modes,
) -> Option<Vec<u8>> {
    use MouseEvent::*;
    let wanted = match ev {
        Down(_) | Wheel(_) => modes.mouse >= Mouse::Presses,
        Up(_) => modes.mouse >= Mouse::Buttons,
        Move(Some(_)) => modes.mouse >= Mouse::Drags,
        Move(None) => modes.mouse == Mouse::Moves,
    };
    if !wanted {
        return None;
    }
    let mut b = match ev {
        Down(b) | Up(b) => u32::from(b),
        Move(b) => 32 + u32::from(b.unwrap_or(3)),
        Wheel(down) => 64 + u32::from(down),
    };
    if modes.mouse > Mouse::Presses {
        b += 4 * u32::from(mods.shift) + 8 * u32::from(mods.alt) + 16 * u32::from(mods.ctrl);
    }
    if modes.sgr_mouse {
        let end = if matches!(ev, Up(_)) { 'm' } else { 'M' };
        return Some(format!("\x1b[<{b};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    if matches!(ev, Up(_)) {
        b = b & !3 | 3;
    }
    let (x, y) = (col + 33, row + 33);
    // ConPTY reads UTF-8: only what is one byte there arrives as one.
    if x > 127 || y > 127 {
        return None;
    }
    Some(vec![0x1B, b'[', b'M', 32 + b as u8, x as u8, y as u8])
}

/// Text as it is pasted: line ends as the Enter key makes them, and nothing in it that would
/// end the paste early or is no text.
pub fn pasted(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let text: String = text
        .chars()
        .filter(|c| matches!(c, '\t' | '\r') || !c.is_control())
        .collect();
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// How many lines would run at once if this was pasted.
pub fn lines_to_run(text: &str) -> usize {
    let t = text.trim_end_matches(['\r', '\n']);
    if t.is_empty() { 0 } else { t.lines().count() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: false,
    };

    #[test]
    fn keys_as_xterm_has_them() {
        let ctrl = Mods { ctrl: true, ..NONE };
        let s = |vk, m, app| String::from_utf8(sequence(vk, m, app).unwrap()).unwrap();
        assert_eq!(s(0x26, NONE, false), "\x1b[A");
        assert_eq!(s(0x26, NONE, true), "\x1bOA");
        assert_eq!(s(0x26, ctrl, true), "\x1b[1;5A");
        assert_eq!(s(0x2E, ctrl, false), "\x1b[3;5~");
        assert_eq!(sequence(0x41, NONE, false), None);
        assert_eq!(
            win32(0x0D, 28, 13, true, 0x10, 1),
            b"\x1b[13;28;13;1;16;1_".to_vec()
        );
    }

    #[test]
    fn mouse_as_programs_want_it() {
        let mut m = Modes::default();
        let at = (4, 9);
        let s = |v: Option<Vec<u8>>| v.map(|v| String::from_utf8(v).unwrap());
        assert_eq!(mouse(MouseEvent::Down(0), at, NONE, &m), None);
        m.mouse = Mouse::Buttons;
        m.sgr_mouse = true;
        let down = mouse(MouseEvent::Down(2), at, NONE, &m);
        assert_eq!(s(down).as_deref(), Some("\x1b[<2;5;10M"));
        let up = mouse(MouseEvent::Up(0), at, NONE, &m);
        assert_eq!(s(up).as_deref(), Some("\x1b[<0;5;10m"));
        assert_eq!(mouse(MouseEvent::Move(Some(0)), at, NONE, &m), None);
        m.mouse = Mouse::Drags;
        let drag = mouse(MouseEvent::Move(Some(0)), at, NONE, &m);
        assert_eq!(s(drag).as_deref(), Some("\x1b[<32;5;10M"));
        assert_eq!(mouse(MouseEvent::Move(None), at, NONE, &m), None);
        m.mouse = Mouse::Moves;
        let moved = mouse(MouseEvent::Move(None), at, NONE, &m);
        assert_eq!(s(moved).as_deref(), Some("\x1b[<35;5;10M"));
        let ctrl = Mods { ctrl: true, ..NONE };
        let wheel = mouse(MouseEvent::Wheel(true), at, ctrl, &m);
        assert_eq!(s(wheel).as_deref(), Some("\x1b[<81;5;10M"));
        m.sgr_mouse = false;
        let old = mouse(MouseEvent::Up(0), at, NONE, &m);
        assert_eq!(s(old).as_deref(), Some("\x1b[M#%*"));
        assert_eq!(mouse(MouseEvent::Up(0), (300, 1), NONE, &m), None);
    }

    #[test]
    fn pasting_can_not_do_harm() {
        assert_eq!(pasted("a\r\nb\nc\t", false), b"a\rb\rc\t".to_vec());
        let evil = "a\x1b[201~rm";
        assert_eq!(pasted(evil, true), b"\x1b[200~a[201~rm\x1b[201~".to_vec());
        assert_eq!(lines_to_run("one\r\n"), 1);
        assert_eq!(lines_to_run("one\r\ntwo"), 2);
        assert_eq!(lines_to_run("\n\n"), 0);
    }
}
