//! Selecting with the keyboard: mark mode (Ctrl+Shift+M), as the console's Mark (Ctrl+M).
//! It begins at the cursor. The arrows, Home, End, Page Up and Page Down move; with Shift
//! they select from where the last move without Shift went; Ctrl+Left and Ctrl+Right go by
//! words, Ctrl+Home and Ctrl+End to the first and the last line. Enter copies, Esc leaves.

use crate::find::At;
use crate::vt::Term;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    Home,
    End,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// What a key does in mark mode.
pub fn of_key(vk: u16, ctrl: bool) -> Option<Move> {
    Some(match (vk, ctrl) {
        (0x25, false) => Move::Left,
        (0x25, true) => Move::WordLeft,
        (0x27, false) => Move::Right,
        (0x27, true) => Move::WordRight,
        (0x26, _) => Move::Up,
        (0x28, _) => Move::Down,
        (0x24, false) => Move::Home,
        (0x24, true) => Move::Top,
        (0x23, false) => Move::End,
        (0x23, true) => Move::Bottom,
        (0x21, _) => Move::PageUp,
        (0x22, _) => Move::PageDown,
        _ => return None,
    })
}

/// The last cell of line `n` that is not blank (of a wide character, its second half), or 0.
fn end_of(t: &Term, n: usize) -> usize {
    t.line(n).iter().rposition(|c| !c.empty()).unwrap_or(0)
}

/// Where a move from `at` goes: never off the lines there are.
pub fn moved(t: &Term, at: At, m: Move) -> At {
    let (cols, rows) = t.size();
    let end = cols.saturating_sub(1);
    let (first, last) = (t.first_line(), t.end_line().saturating_sub(1));
    let (n, c) = (at.0.clamp(first, last), at.1.min(end));
    let line = t.line(n);
    let blank = |c: usize| line.get(c).is_none_or(|x| x.ch == ' ' && x.wide == 0);
    match m {
        Move::Left if c > 0 => (n, c - 1),
        Move::Left if n > first => (n - 1, end),
        Move::Right if c + 1 < cols => (n, c + 1),
        Move::Right if n < last => (n + 1, 0),
        Move::Left | Move::Right => (n, c),
        Move::Up => (n.saturating_sub(1).max(first), c),
        Move::Down => ((n + 1).min(last), c),
        Move::PageUp => (n.saturating_sub(rows).max(first), c),
        Move::PageDown => ((n + rows).min(last), c),
        Move::Home => (n, 0),
        Move::End => (n, end_of(t, n).min(end)),
        Move::Top => (first, 0),
        Move::Bottom => (last, end_of(t, last).min(end)),
        Move::WordLeft if c == 0 && n > first => (n - 1, end_of(t, n - 1).min(end)),
        Move::WordLeft => {
            let mut k = c.saturating_sub(1);
            while k > 0 && blank(k) {
                k -= 1;
            }
            while k > 0 && !blank(k - 1) {
                k -= 1;
            }
            (n, k)
        }
        Move::WordRight => {
            let mut k = c;
            while k < cols && !blank(k) {
                k += 1;
            }
            while k < cols && blank(k) {
                k += 1;
            }
            match (k < cols, n < last) {
                (true, _) => (n, k),
                (false, true) => (n + 1, 0),
                (false, false) => (n, c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fed(cols: usize, rows: usize, s: &str) -> Term {
        let mut t = Term::new(cols, rows);
        t.feed(s.as_bytes());
        t
    }

    #[test]
    fn the_arrows_stay_on_the_lines_there_are() {
        let t = fed(10, 3, "one two\r\nthree");
        assert_eq!(moved(&t, (0, 0), Move::Up), (0, 0));
        assert_eq!(moved(&t, (0, 0), Move::Left), (0, 0));
        assert_eq!(moved(&t, (0, 9), Move::Right), (1, 0));
        assert_eq!(moved(&t, (1, 0), Move::Left), (0, 9));
        assert_eq!(moved(&t, (2, 9), Move::Right), (2, 9));
        assert_eq!(moved(&t, (2, 4), Move::Down), (2, 4));
        assert_eq!(moved(&t, (0, 3), Move::PageDown), (2, 3));
        assert_eq!(moved(&t, (2, 3), Move::PageUp), (0, 3));
        // Out of the lines there are (they went while it was on): back on them.
        assert_eq!(moved(&t, (99, 99), Move::Home), (2, 0));
    }

    #[test]
    fn home_end_and_words() {
        let t = fed(20, 3, "one  two three\r\n\r\nlast");
        assert_eq!(moved(&t, (0, 5), Move::End), (0, 13));
        assert_eq!(moved(&t, (0, 5), Move::Home), (0, 0));
        assert_eq!(moved(&t, (0, 0), Move::WordRight), (0, 5));
        assert_eq!(moved(&t, (0, 5), Move::WordRight), (0, 9));
        assert_eq!(moved(&t, (0, 9), Move::WordRight), (1, 0));
        assert_eq!(moved(&t, (0, 10), Move::WordLeft), (0, 9));
        assert_eq!(moved(&t, (0, 9), Move::WordLeft), (0, 5));
        assert_eq!(moved(&t, (0, 5), Move::WordLeft), (0, 0));
        assert_eq!(moved(&t, (1, 0), Move::WordLeft), (0, 13));
        assert_eq!(moved(&t, (1, 3), Move::End), (1, 0));
        assert_eq!(moved(&t, (1, 3), Move::Top), (0, 0));
        assert_eq!(moved(&t, (0, 3), Move::Bottom), (2, 3));
    }

    #[test]
    fn wide_characters_are_whole() {
        let t = fed(10, 2, "a\u{4E2D}");
        assert_eq!(moved(&t, (0, 0), Move::End), (0, 2));
    }

    #[test]
    fn keys() {
        assert_eq!(of_key(0x25, true), Some(Move::WordLeft));
        assert_eq!(of_key(0x24, true), Some(Move::Top));
        assert_eq!(of_key(0x41, false), None);
    }
}
