//! Text in Windows' own (ANSI) code page, for files that are not Unicode.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/stringapiset/nf-stringapiset-multibytetowidechar>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/stringapiset/nf-stringapiset-widechartomultibyte>

use windows::Win32::Globalization::{
    CP_UTF8, GetACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar, WC_NO_BEST_FIT_CHARS,
    WideCharToMultiByte,
};
use windows::core::PCSTR;

/// This PC's code page; Western European where Windows was told to use UTF-8 for it, because a
/// file that gets here is not UTF-8.
pub fn ansi() -> u32 {
    // SAFETY: a plain query.
    let cp = unsafe { GetACP() };
    if cp == CP_UTF8 { 1252 } else { cp }
}

/// The code page of old DOS programs, which names in old ZIP files are in.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-getoemcp>
pub fn oem() -> u32 {
    // SAFETY: a plain query.
    let cp = unsafe { windows::Win32::Globalization::GetOEMCP() };
    if cp == CP_UTF8 { 437 } else { cp }
}

/// Reads bytes in code page `cp`. Every byte becomes something; nothing is refused.
pub fn decode(cp: u32, bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    // In pieces of a few MB that end at a line break, so no character is cut in two.
    let mut rest = bytes;
    while !rest.is_empty() {
        let mut n = rest.len().min(4 << 20);
        if n < rest.len() {
            n = rest[..n]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(n, |i| i + 1);
        }
        let (piece, after) = rest.split_at(n);
        rest = after;
        let mut units = vec![0u16; piece.len() * 2];
        let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
        // SAFETY: both slices are valid for the call; the output has room for two units for
        // each byte, which is more than any code page needs.
        let got = unsafe { MultiByteToWideChar(cp, flags, piece, Some(&mut units)) };
        if got > 0 {
            out.push_str(&String::from_utf16_lossy(&units[..got as usize]));
        } else {
            out.extend(piece.iter().map(|&b| b as char));
        }
    }
    out
}

/// Writes text in code page `cp`, and whether all of it could be: what the code page does not
/// have is written as "?".
pub fn encode(cp: u32, text: &str) -> (Vec<u8>, bool) {
    if text.is_empty() {
        return (Vec::new(), true);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = vec![0u8; units.len() * 4];
    let mut lost = windows::core::BOOL(0);
    // SAFETY: both slices and `lost` are valid for the call.
    let n = unsafe {
        WideCharToMultiByte(
            cp,
            WC_NO_BEST_FIT_CHARS,
            &units,
            Some(&mut out),
            PCSTR::null(),
            Some(&mut lost),
        )
    };
    out.truncate(n.max(0) as usize);
    (out, n > 0 && !lost.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn western_european_round_trips() {
        let all: Vec<u8> = (1..=255).collect();
        let s = decode(1252, &all);
        assert!(s.contains('é') && s.contains('€'));
        assert_eq!(encode(1252, &s), (all, true));
    }

    #[test]
    fn says_what_is_lost() {
        assert_eq!(encode(1252, "a日"), (b"a?".to_vec(), false));
        assert_eq!(encode(1252, ""), (Vec::new(), true));
    }
}
