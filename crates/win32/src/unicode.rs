//! What Unicode calls its characters: from the copy of ICU that Windows 10 and 11 come with.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/intl/international-components-for-unicode--icu->
//! - <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/uchar_8h.html>

use windows::Win32::Globalization::{
    U_LONG_PROPERTY_NAME, U_UNICODE_CHAR_NAME, UCHAR_BLOCK, UErrorCode, u_charName, u_charType,
    u_getPropertyValueName, ublock_getCode,
};
use windows::core::PCSTR;

/// The name of a character ("LATIN SMALL LETTER A"); `None` for one that has none.
pub fn name(c: u32) -> Option<String> {
    let mut b = [0u8; 128];
    let mut e = UErrorCode(0);
    // SAFETY: the buffer is written to (the metadata has it as a constant string, the
    // function doesn't); its size is passed with it, and the result is NUL-terminated when
    // it fits.
    let n = unsafe {
        u_charName(
            i32::try_from(c).ok()?,
            U_UNICODE_CHAR_NAME,
            PCSTR(b.as_mut_ptr()),
            b.len() as i32,
            &mut e,
        )
    };
    let n = usize::try_from(n).ok().filter(|n| *n > 0 && *n < b.len())?;
    (e.0 <= 0).then(|| String::from_utf8_lossy(&b[..n]).into_owned())
}

/// ICU's general categories a person can't see: unassigned, control, format, private use,
/// surrogate, line and paragraph separators.
/// <https://unicode-org.github.io/icu-docs/apidoc/released/icu4c/uchar_8h.html>
const UNSEEN: [i8; 6] = [0, 13, 14, 15, 16, 18];

/// Something is seen of it (a letter, a sign, a space); private characters count, as fonts
/// keep their own signs there.
pub fn seen(c: u32) -> bool {
    let Ok(c) = i32::try_from(c) else {
        return false;
    };
    // SAFETY: a plain query.
    !UNSEEN.contains(&unsafe { u_charType(c) })
}

/// The block a character is in, as a number.
pub fn block(c: u32) -> i32 {
    // SAFETY: a plain query.
    unsafe { ublock_getCode(c as i32) }.0
}

/// What a block is called.
pub fn block_name(block: i32) -> String {
    // SAFETY: a plain query; the name is a constant of ICU's.
    unsafe {
        let p = u_getPropertyValueName(UCHAR_BLOCK, block, U_LONG_PROPERTY_NAME);
        if p.is_null() {
            String::new()
        } else {
            p.to_string().unwrap_or_default().replace('_', " ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_blocks() {
        assert_eq!(name(0x61).as_deref(), Some("LATIN SMALL LETTER A"));
        assert_eq!(name(0x20AC).as_deref(), Some("EURO SIGN"));
        assert_eq!(name(0xE000), None);
        assert!(seen(0x61) && seen(0xE000));
        assert!(!seen(0x07) && !seen(0xD800) && !seen(0xFFFF));
        assert_eq!(block_name(block(0x41)), "Basic Latin");
        assert_eq!(block(0x3B1), block(0x3B2));
    }
}
