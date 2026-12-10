//! Fixed-width text (terminals) drawn as glyph runs. Laying text out (`DrawText`) costs more
//! than drawing it; when every character is as wide as the next there is nothing to lay out.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1/nf-d2d1-id2d1rendertarget-drawglyphrun>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/ns-dwrite-dwrite_glyph_run>

use core::cell::RefCell;
use core::mem::ManuallyDrop;
use std::collections::HashMap;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_GLYPH_RUN, DWRITE_LINE_METRICS, DWRITE_MEASURING_MODE_NATURAL,
    IDWriteFontFace,
};
use windows::core::PCWSTR;
use windows_numerics::Vector2;

use crate::{Canvas, Color, Renderer, Result, TextStyle};

/// One weight and size of a fixed-width font.
pub struct MonoFont {
    face: IDWriteFontFace,
    size: f32,
    /// Width of every character.
    pub advance: f32,
    line: f32,
    baseline: f32,
    /// Glyph numbers; 0: the font has no such character.
    ascii: [u16; 128],
    others: RefCell<HashMap<char, u16>>,
}

impl Renderer {
    /// The font that `style` (made from the same family, size and weight) draws with, whose
    /// characters are `advance` wide; or its italics.
    pub fn mono_font(
        &self,
        family: &str,
        size: f32,
        (weight, italic): (DWRITE_FONT_WEIGHT, bool),
        style: &TextStyle,
        advance: f32,
    ) -> Result<MonoFont> {
        let name = crow_win32::wide(family);
        let mut line = [DWRITE_LINE_METRICS::default()];
        // SAFETY: live factory; the name is NUL-terminated; out-pointers outlive their calls
        // and the arrays hold the counts passed.
        unsafe {
            let mut fonts = None;
            self.dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let fonts = fonts.ok_or_else(crow_win32::Error::empty)?;
            let (mut at, mut found) = (0u32, windows::core::BOOL(0));
            fonts.FindFamilyName(PCWSTR(name.as_ptr()), &mut at, &mut found)?;
            if !found.as_bool() {
                return Err(crow_win32::Error::empty());
            }
            let slope = match italic {
                true => DWRITE_FONT_STYLE_ITALIC,
                false => DWRITE_FONT_STYLE_NORMAL,
            };
            let face = fonts
                .GetFontFamily(at)?
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, slope)?
                .CreateFontFace()?;
            let sample: Vec<u16> = "M".encode_utf16().collect();
            let layout = self
                .dwrite
                .CreateTextLayout(&sample, &style.format, 1000.0, 1000.0)?;
            let mut count = 0;
            layout.GetLineMetrics(Some(&mut line), &mut count)?;
            let points: [u32; 128] = core::array::from_fn(|i| i as u32);
            let mut ascii = [0u16; 128];
            face.GetGlyphIndices(points.as_ptr(), 128, ascii.as_mut_ptr())?;
            Ok(MonoFont {
                face,
                size,
                advance,
                line: line[0].height,
                baseline: line[0].baseline,
                ascii,
                others: Default::default(),
            })
        }
    }
}

impl Renderer {
    /// The installed font families whose characters are all as wide as each other.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/dwrite_1/nf-dwrite_1-idwritefont1-ismonospacedfont>
    pub fn mono_families(&self) -> Result<Vec<String>> {
        use windows::Win32::Graphics::DirectWrite::IDWriteFont1;
        use windows::core::Interface;
        let all = self.font_families()?;
        let mut fonts = None;
        // SAFETY: live factory; the out-pointer outlives the call.
        unsafe { self.dwrite.GetSystemFontCollection(&mut fonts, false)? };
        let fonts = fonts.ok_or_else(crow_win32::Error::empty)?;
        let mono = |i: u32| -> Result<bool> {
            // SAFETY: live interfaces, and an index below the collection's count.
            unsafe {
                let font = fonts.GetFontFamily(i)?.GetFont(0)?;
                Ok(font.cast::<IDWriteFont1>()?.IsMonospacedFont().as_bool()
                    && !font.IsSymbolFont().as_bool())
            }
        };
        let mut v: Vec<String> = (0u32..)
            .zip(all)
            .filter(|(i, _)| mono(*i).unwrap_or(false))
            .map(|(_, (name, _))| name)
            .collect();
        v.sort();
        Ok(v)
    }
}

impl MonoFont {
    fn glyph(&self, c: char) -> u16 {
        if let Some(&g) = self.ascii.get(c as usize) {
            return g;
        }
        *self.others.borrow_mut().entry(c).or_insert_with(|| {
            let mut g = 0u16;
            // SAFETY: one code point in, one glyph out.
            let r = unsafe { self.face.GetGlyphIndices(&(c as u32), 1, &mut g) };
            r.map_or(0, |()| g)
        })
    }

    pub fn has(&self, c: char) -> bool {
        self.glyph(c) != 0
    }
}

impl Canvas<'_> {
    /// Draws one line of characters the font has (others leave a gap) from `x`, vertically
    /// centered between `y` and `y + h`: what [`Canvas::text`] shows, for much less work.
    pub fn mono_text(
        &mut self,
        text: impl IntoIterator<Item = char>,
        font: &MonoFont,
        x: f32,
        (y, h): (f32, f32),
        color: Color,
    ) {
        let blank = font.ascii[b' ' as usize];
        let glyphs: Vec<u16> = text
            .into_iter()
            .map(|c| match font.glyph(c) {
                0 => blank,
                g => g,
            })
            .collect();
        self.queue(glyphs.len());
        let advances = vec![font.advance; glyphs.len()];
        let (mut dpi, mut dpi_y) = (96.0, 96.0);
        // SAFETY: live target; out-pointers outlive the call.
        unsafe { self.rt.GetDpi(&mut dpi, &mut dpi_y) };
        // Text layouts put the baseline on a whole pixel.
        let k = dpi_y / 96.0;
        let base = ((y + (h - font.line) / 2.0 + font.baseline) * k).round() / k;
        let mut run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(font.face.clone())),
            fontEmSize: font.size,
            glyphCount: glyphs.len() as u32,
            glyphIndices: glyphs.as_ptr(),
            glyphAdvances: advances.as_ptr(),
            ..Default::default()
        };
        let b = self.brush(color);
        // SAFETY: between BeginDraw and EndDraw on a live target; the run's arrays hold
        // `glyphCount` entries and outlive the call; the font reference taken for the run is
        // released once, after it.
        unsafe {
            let at = Vector2 { x, y: base };
            self.rt
                .DrawGlyphRun(at, &run, b, DWRITE_MEASURING_MODE_NATURAL);
            ManuallyDrop::drop(&mut run.fontFace);
        }
    }
}
