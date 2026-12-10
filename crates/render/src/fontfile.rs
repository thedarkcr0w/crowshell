//! Fonts in a file, which need not be installed.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/directwrite/custom-font-sets-win10>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite_3/nf-dwrite_3-idwritefontsetbuilder1-addfontfile>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nf-dwrite-idwritefont-getinformationalstrings>

use std::path::Path;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_SIMULATIONS_NONE, DWRITE_INFORMATIONAL_STRING_COPYRIGHT_NOTICE,
    DWRITE_INFORMATIONAL_STRING_DESIGNER, DWRITE_INFORMATIONAL_STRING_ID,
    DWRITE_INFORMATIONAL_STRING_LICENSE_DESCRIPTION, DWRITE_INFORMATIONAL_STRING_MANUFACTURER,
    DWRITE_INFORMATIONAL_STRING_SAMPLE_TEXT, DWRITE_INFORMATIONAL_STRING_VERSION_STRINGS,
    IDWriteFactory5, IDWriteFont, IDWriteFont1, IDWriteFontCollection, IDWriteLocalizedStrings,
};
use windows::core::{BOOL, Interface, PCWSTR};

use crate::fonts::ranges_of;
use crate::{Align, Renderer, Result, TextStyle};

/// One of the fonts of a file.
pub struct FontFace {
    /// "Crow Sans" and "Bold".
    pub family: String,
    pub name: String,
    /// What it says about itself, label and text.
    pub facts: Vec<(&'static str, String)>,
    /// What its makers want it to be shown with.
    pub sample: Option<String>,
    font: IDWriteFont,
}

pub struct FontFile {
    collection: IDWriteFontCollection,
    pub faces: Vec<FontFace>,
}

/// The English one of some strings, else the first.
///
/// # Safety
/// `s` must be live.
unsafe fn english(s: &IDWriteLocalizedStrings) -> Result<String> {
    // SAFETY: per the contract; out-pointers outlive their calls; the buffer holds the length
    // asked for plus the terminator.
    unsafe {
        let (mut at, mut found) = (0u32, BOOL(0));
        let en = crow_win32::wide("en-us");
        let _ = s.FindLocaleName(PCWSTR(en.as_ptr()), &mut at, &mut found);
        if !found.as_bool() {
            at = 0;
        }
        let mut buf = vec![0u16; s.GetStringLength(at)? as usize + 1];
        s.GetString(at, &mut buf)?;
        buf.pop();
        Ok(String::from_utf16_lossy(&buf))
    }
}

fn says(font: &IDWriteFont, id: DWRITE_INFORMATIONAL_STRING_ID) -> Option<String> {
    let (mut s, mut there) = (None, BOOL(0));
    // SAFETY: a live font; out-pointers outlive the call; the strings are live after it.
    let text = unsafe {
        font.GetInformationalStrings(id, &mut s, &mut there).ok()?;
        english(&s.filter(|_| there.as_bool())?).ok()?
    };
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

impl Renderer {
    /// The fonts in a file (`.ttf`, `.otf`, `.ttc`); an error when there are none.
    pub fn font_file(&self, path: &Path) -> Result<FontFile> {
        let w = crow_win32::wide(&path.to_string_lossy());
        // SAFETY: live factory; the path is NUL-terminated and outlives its call.
        let collection: IDWriteFontCollection = unsafe {
            let factory: IDWriteFactory5 = self.dwrite.cast()?;
            let builder = factory.CreateFontSetBuilder()?;
            let file = factory.CreateFontFileReference(PCWSTR(w.as_ptr()), None)?;
            builder.AddFontFile(&file)?;
            let set = builder.CreateFontSet()?;
            factory.CreateFontCollectionFromFontSet(&set)?.cast()?
        };
        let mut faces = Vec::new();
        // SAFETY: a live collection; indices are below the counts asked for.
        unsafe {
            for i in 0..collection.GetFontFamilyCount() {
                let family = collection.GetFontFamily(i)?;
                let name = english(&family.GetFamilyNames()?)?;
                for j in 0..family.GetFontCount() {
                    let font = family.GetFont(j)?;
                    // Only what is in the file, not what can be made of it.
                    if font.GetSimulations() != DWRITE_FONT_SIMULATIONS_NONE {
                        continue;
                    }
                    const FACTS: [(&str, DWRITE_INFORMATIONAL_STRING_ID); 5] = [
                        ("Version", DWRITE_INFORMATIONAL_STRING_VERSION_STRINGS),
                        ("Designer", DWRITE_INFORMATIONAL_STRING_DESIGNER),
                        ("Maker", DWRITE_INFORMATIONAL_STRING_MANUFACTURER),
                        ("Copyright", DWRITE_INFORMATIONAL_STRING_COPYRIGHT_NOTICE),
                        ("License", DWRITE_INFORMATIONAL_STRING_LICENSE_DESCRIPTION),
                    ];
                    faces.push(FontFace {
                        family: name.clone(),
                        name: english(&font.GetFaceNames()?)?,
                        facts: FACTS
                            .iter()
                            .filter_map(|(label, id)| Some((*label, says(&font, *id)?)))
                            .collect(),
                        sample: says(&font, DWRITE_INFORMATIONAL_STRING_SAMPLE_TEXT),
                        font,
                    });
                }
            }
        }
        if faces.is_empty() {
            return Err(crow_win32::Error::empty());
        }
        Ok(FontFile { collection, faces })
    }
}

impl FontFile {
    /// Text in one of the fonts. What a font doesn't have is shown in Windows' own.
    pub fn style(&self, r: &Renderer, face: usize, size: f32, align: Align) -> Result<TextStyle> {
        let f = self.faces.get(face).ok_or_else(crow_win32::Error::empty)?;
        // SAFETY: a live font.
        let (weight, style, stretch) =
            unsafe { (f.font.GetWeight(), f.font.GetStyle(), f.font.GetStretch()) };
        let of = (Some(&self.collection), weight, style, stretch);
        r.text_style_of(&f.family, size, of, align)
    }

    /// The characters of one of the fonts, as ranges (first and last).
    pub fn characters(&self, face: usize) -> Result<Vec<(u32, u32)>> {
        let f = self.faces.get(face).ok_or_else(crow_win32::Error::empty)?;
        ranges_of(&f.font.cast::<IDWriteFont1>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_font_file() {
        let r = Renderer::new().unwrap();
        let f = r
            .font_file(Path::new(r"C:\Windows\Fonts\arial.ttf"))
            .unwrap();
        assert_eq!(f.faces[0].family, "Arial");
        assert!(f.faces[0].facts.iter().any(|(l, _)| *l == "Version"));
        let v = f.characters(0).unwrap();
        assert!(v.iter().any(|(a, b)| (*a..=*b).contains(&0x41)));
        let s = f.style(&r, 0, 20.0, Align::Leading).unwrap();
        let wide: Vec<u16> = "mmmm".encode_utf16().collect();
        assert!(r.measure(&wide, &s) > 20.0);
        assert!(r.font_file(Path::new(r"C:\Windows\win.ini")).is_err());
        assert!(r.font_file(Path::new(r"C:\no\such.ttf")).is_err());
    }
}
