//! How far the mouse wheel scrolls: the user's "lines at a time" (Settings, Mouse), which
//! programs that draw themselves have to follow themselves.
//! <https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-mousewheel>

use crate::inputprefs;

/// How many lines Windows scrolls unless told otherwise.
const DEFAULT: f32 = 3.0;

/// How far `notches` of the wheel go: `step` for each one as Windows comes (three lines), in
/// the same measure and proportion for more or fewer lines, and `page` for each one when the
/// user wants a screen at a time.
pub fn by(notches: f32, step: f32, page: f32) -> f32 {
    travelled(inputprefs::scroll_lines(), notches, step, page)
}

fn travelled(lines: Option<u32>, notches: f32, step: f32, page: f32) -> f32 {
    match lines {
        Some(inputprefs::PAGE_SCROLL) => notches * page.max(step),
        // The plain way: exactly as far as ever.
        None | Some(3) => notches * step,
        Some(n) => notches * step * n as f32 / DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_lines_as_the_user_wants() {
        let go = |lines| travelled(lines, -2.0, 90.0, 400.0);
        assert_eq!(go(Some(3)), -180.0);
        assert_eq!(go(None), -180.0);
        assert_eq!(go(Some(1)), -60.0);
        assert_eq!(go(Some(10)), -600.0);
        assert_eq!(go(Some(0)), 0.0);
        assert_eq!(go(Some(inputprefs::PAGE_SCROLL)), -800.0);
        // Of a list that isn't there yet, no less than the plain way.
        let none = travelled(Some(inputprefs::PAGE_SCROLL), 1.0, 90.0, 0.0);
        assert_eq!(none, 90.0);
    }
}
