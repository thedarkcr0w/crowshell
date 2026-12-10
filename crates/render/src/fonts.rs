//! What a font has.
//! <https://learn.microsoft.com/en-us/windows/win32/api/dwrite_1/nf-dwrite_1-idwritefont1-getunicoderanges>

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_UNICODE_RANGE, IDWriteFont1,
};
use windows::core::{BOOL, Interface, PCWSTR};

use crate::{Renderer, Result, WEIGHT_NORMAL};

impl Renderer {
    /// The characters a font family has, as ranges (first and last). Empty when there is no
    /// such font.
    pub fn font_characters(&self, family: &str) -> Result<Vec<(u32, u32)>> {
        let name = crow_win32::wide(family);
        // SAFETY: live factory; the name is NUL-terminated; out-pointers outlive their calls
        // and the array holds the count asked for first.
        unsafe {
            let mut fonts = None;
            self.dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let fonts = fonts.ok_or_else(crow_win32::Error::empty)?;
            let (mut at, mut found) = (0u32, BOOL(0));
            fonts.FindFamilyName(PCWSTR(name.as_ptr()), &mut at, &mut found)?;
            if !found.as_bool() {
                return Ok(Vec::new());
            }
            let font: IDWriteFont1 = fonts
                .GetFontFamily(at)?
                .GetFirstMatchingFont(
                    WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )?
                .cast()?;
            ranges_of(&font)
        }
    }
}

/// The characters a font has, as ranges.
pub(crate) fn ranges_of(font: &IDWriteFont1) -> Result<Vec<(u32, u32)>> {
    let mut count = 0;
    // SAFETY: a live font; out-pointers outlive their calls and the array holds the count
    // asked for first.
    unsafe {
        // Says how many there are, as an error.
        let _ = font.GetUnicodeRanges(None, &mut count);
        let mut ranges = vec![DWRITE_UNICODE_RANGE::default(); count as usize];
        if count > 0 {
            font.GetUnicodeRanges(Some(&mut ranges), &mut count)?;
        }
        ranges.truncate(count as usize);
        Ok(ranges.into_iter().map(|r| (r.first, r.last)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_have_letters() {
        let r = Renderer::new().unwrap();
        let v = r.font_characters("Segoe UI").unwrap();
        assert!(v.iter().any(|(a, b)| (*a..=*b).contains(&0x41)));
        assert!(r.font_characters("No such font").unwrap().is_empty());
    }
}
