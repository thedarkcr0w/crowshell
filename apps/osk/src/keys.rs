//! The keys of the on-screen keyboard: which there are, how wide, and where.

use crow_render::Rect;
use crow_win32::typing::Press;

/// Keys that are held for the next one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mod {
    Shift,
    Ctrl,
    Alt,
    AltGr,
    Win,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    /// Types what the layout says is at this scan code.
    Char(u16),
    Key(Press),
    Hold(Mod),
    Caps,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key {
    pub what: What,
    /// Empty: what it types. One character of the private use area: a sign of the icon font.
    pub label: &'static str,
    /// In widths of a letter's key.
    pub w: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shape {
    /// The row with Esc and the function keys.
    pub functions: bool,
    /// The number pad.
    pub pad: bool,
    /// The key between the left Shift and the next letter.
    pub extra: bool,
    /// The right Alt is AltGr.
    pub alt_gr: bool,
}

const fn key(what: What, label: &'static str, w: f32) -> Key {
    Key { what, label, w }
}

fn at(scan: u16, label: &'static str, w: f32) -> Key {
    key(What::Key(Press::At(scan, false)), label, w)
}

fn far(scan: u16, label: &'static str, w: f32) -> Key {
    key(What::Key(Press::At(scan, true)), label, w)
}

fn is(vk: u16, label: &'static str, w: f32) -> Key {
    key(What::Key(Press::Is(vk)), label, w)
}

fn chars(scans: impl IntoIterator<Item = u16>) -> impl Iterator<Item = Key> {
    scans.into_iter().map(|s| key(What::Char(s), "", 1.0))
}

const VK_SNAPSHOT: u16 = 0x2C;
const VK_PAUSE: u16 = 0x13;

/// The letters and all around them: 15 wide.
fn main_rows(s: Shape) -> Vec<Vec<Key>> {
    let mut rows = Vec::new();
    if s.functions {
        let mut v = vec![at(0x01, "Esc", 1.0)];
        const NAMES: [&str; 12] = [
            "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
        ];
        for (i, n) in NAMES.into_iter().enumerate() {
            let scan = [
                0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
            ][i];
            v.push(at(scan, n, 1.0));
        }
        v.push(is(VK_SNAPSHOT, "PrtSc", 1.0));
        v.push(is(VK_PAUSE, "Pause", 1.0));
        rows.push(v);
    }
    let mut v: Vec<Key> = chars([0x29]).chain(chars(0x02..=0x0D)).collect();
    v.push(at(0x0E, "\u{E750}", 2.0));
    rows.push(v);

    let mut v = vec![at(0x0F, "Tab", 1.5)];
    v.extend(chars(0x10..=0x1B));
    v.push(Key {
        w: 1.5,
        ..key(What::Char(0x2B), "", 1.5)
    });
    rows.push(v);

    let mut v = vec![key(What::Caps, "Caps", 1.75)];
    v.extend(chars(0x1E..=0x28));
    v.push(at(0x1C, "Enter", 2.25));
    rows.push(v);

    let shift = key(What::Hold(Mod::Shift), "Shift", 2.25);
    let mut v = vec![Key {
        w: if s.extra { 1.25 } else { 2.25 },
        ..shift
    }];
    if s.extra {
        v.extend(chars([0x56]));
    }
    v.extend(chars(0x2C..=0x35));
    v.push(Key { w: 1.75, ..shift });
    v.push(far(0x48, "\u{E70E}", 1.0));
    rows.push(v);

    rows.push(vec![
        key(What::Hold(Mod::Ctrl), "Ctrl", 1.5),
        key(What::Hold(Mod::Win), "Win", 1.25),
        key(What::Hold(Mod::Alt), "Alt", 1.25),
        key(What::Char(0x39), " ", 5.75),
        if s.alt_gr {
            key(What::Hold(Mod::AltGr), "AltGr", 1.25)
        } else {
            key(What::Hold(Mod::Alt), "Alt", 1.25)
        },
        far(0x5D, "\u{E700}", 1.0),
        far(0x4B, "\u{E76B}", 1.0),
        far(0x50, "\u{E70D}", 1.0),
        far(0x4D, "\u{E76C}", 1.0),
    ]);
    rows
}

/// The column beside it.
fn side(functions: bool) -> Vec<Key> {
    let mut v = Vec::new();
    if functions {
        v.push(far(0x52, "Ins", 1.0));
    }
    v.extend([
        far(0x47, "Home", 1.0),
        far(0x4F, "End", 1.0),
        far(0x49, "PgUp", 1.0),
        far(0x51, "PgDn", 1.0),
        far(0x53, "Del", 1.0),
    ]);
    v
}

/// The number pad's five rows, four wide: place, size, key.
fn pad() -> Vec<(f32, f32, f32, f32, Key)> {
    let one = |x, y, k| (x, y, 1.0, 1.0, k);
    vec![
        one(0.0, 0.0, is(0x90, "Num", 1.0)),
        one(1.0, 0.0, is(0x6F, "/", 1.0)),
        one(2.0, 0.0, is(0x6A, "*", 1.0)),
        one(3.0, 0.0, is(0x6D, "\u{2212}", 1.0)),
        one(0.0, 1.0, is(0x67, "7", 1.0)),
        one(1.0, 1.0, is(0x68, "8", 1.0)),
        one(2.0, 1.0, is(0x69, "9", 1.0)),
        (3.0, 1.0, 1.0, 2.0, is(0x6B, "+", 1.0)),
        one(0.0, 2.0, is(0x64, "4", 1.0)),
        one(1.0, 2.0, is(0x65, "5", 1.0)),
        one(2.0, 2.0, is(0x66, "6", 1.0)),
        one(0.0, 3.0, is(0x61, "1", 1.0)),
        one(1.0, 3.0, is(0x62, "2", 1.0)),
        one(2.0, 3.0, is(0x63, "3", 1.0)),
        (3.0, 3.0, 1.0, 2.0, far(0x1C, "Enter", 1.0)),
        (0.0, 4.0, 2.0, 1.0, is(0x60, "0", 2.0)),
        one(2.0, 4.0, is(0x6E, ".", 1.0)),
    ]
}

/// How wide the space between the parts is.
const SPACE: f32 = 0.2;
const MAIN: f32 = 15.0;

/// Every key and where it is, filling `area`.
pub fn lay_out(area: Rect, s: Shape) -> Vec<(Key, Rect)> {
    let rows = main_rows(s);
    let width = MAIN + SPACE + 1.0 + if s.pad { SPACE + 4.0 } else { 0.0 };
    let (u, h) = (area.w / width, area.h / rows.len() as f32);
    let gap = (u.min(h) * 0.07).clamp(1.5, 5.0);
    let place = |x: f32, y: f32, w: f32, t: f32| {
        Rect::new(
            area.x + x * u + gap / 2.0,
            area.y + y * h + gap / 2.0,
            w * u - gap,
            t * h - gap,
        )
    };
    let mut v = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let mut x = 0.0;
        for k in row {
            v.push((*k, place(x, y as f32, k.w, 1.0)));
            x += k.w;
        }
    }
    for (y, k) in side(s.functions).into_iter().enumerate() {
        v.push((k, place(MAIN + SPACE, y as f32, 1.0, 1.0)));
    }
    if s.pad {
        let top = rows.len() as f32 - 5.0;
        let left = MAIN + SPACE + 1.0 + SPACE;
        for (x, y, w, t, k) in pad() {
            v.push((k, place(left + x, top + y, w, t)));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes() -> impl Iterator<Item = Shape> {
        (0..16).map(|b| Shape {
            functions: b & 1 != 0,
            pad: b & 2 != 0,
            extra: b & 4 != 0,
            alt_gr: b & 8 != 0,
        })
    }

    #[test]
    fn rows_are_as_wide_as_the_keyboard() {
        for s in shapes() {
            for row in main_rows(s) {
                let w: f32 = row.iter().map(|k| k.w).sum();
                assert!((w - MAIN).abs() < 1e-4, "{w} {s:?}");
            }
        }
    }

    #[test]
    fn keys_do_not_lie_on_each_other() {
        let area = Rect::new(10.0, 40.0, 900.0, 280.0);
        for s in shapes() {
            let v = lay_out(area, s);
            for (i, (a, ra)) in v.iter().enumerate() {
                assert!(ra.x >= area.x && ra.right() <= area.right() + 0.1);
                assert!(ra.y >= area.y && ra.bottom() <= area.bottom() + 0.1);
                for (b, rb) in &v[i + 1..] {
                    assert!(!ra.overlaps(rb), "{a:?} {b:?}");
                }
            }
        }
    }
}
