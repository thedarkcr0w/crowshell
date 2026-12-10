//! Text with looks of its own in places: bold, italic, underlined, struck through, larger,
//! colored; aligned, with more space between its lines. It belongs to a [`TextBlock`].
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nn-dwrite-idwritetextlayout>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite_3/nn-dwrite_3-idwritetextlayout3>
//!   (`SetLineSpacing`, proportional)

use windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STYLE_ITALIC, DWRITE_LINE_SPACING, DWRITE_LINE_SPACING_METHOD_PROPORTIONAL,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, IDWriteTextLayout3,
};
use windows::core::{BOOL, IUnknown, Interface, PCWSTR};

use crate::{Align, Canvas, Color, Renderer, Result, TextBlock, TextStyle, WEIGHT_BOLD};

/// How some of the characters look.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Looks {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// The size in DIPs, if not the style's.
    pub size: Option<f32>,
}

fn range(from: usize, to: usize) -> DWRITE_TEXT_RANGE {
    DWRITE_TEXT_RANGE {
        startPosition: from as u32,
        length: to.saturating_sub(from) as u32,
    }
}

impl Renderer {
    /// Whether there is a font family of this name.
    pub fn has_font(&self, family: &str) -> bool {
        let name = crow_win32::wide(family);
        // SAFETY: live factory; the name is NUL-terminated; out-pointers outlive their calls.
        unsafe {
            let mut fonts = None;
            if self
                .dwrite
                .GetSystemFontCollection(&mut fonts, false)
                .is_err()
            {
                return false;
            }
            let Some(fonts) = fonts else { return false };
            let (mut at, mut found) = (0u32, BOOL(0));
            let r = fonts.FindFamilyName(PCWSTR(name.as_ptr()), &mut at, &mut found);
            r.is_ok() && found.as_bool()
        }
    }

    /// Lays out a paragraph in `width` DIPs, words too long for a line broken: parts of it
    /// with their looks, its lines `spacing` times as far apart as usual.
    pub fn rich_block(
        &self,
        text: &[u16],
        style: &TextStyle,
        width: f32,
        align: Align,
        spacing: f32,
        parts: &[(usize, usize, Looks)],
    ) -> Result<TextBlock> {
        let b = self.text_block(text, style, width)?;
        let l = &b.layout;
        // SAFETY: a live layout of our own; plain values; ranges past its end are cut by it.
        unsafe {
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            l.SetTextAlignment(match align {
                Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            for (from, to, k) in parts {
                let at = range(*from, *to);
                if k.bold {
                    l.SetFontWeight(WEIGHT_BOLD, at)?;
                }
                if k.italic {
                    l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, at)?;
                }
                if k.underline {
                    l.SetUnderline(true, at)?;
                }
                if k.strike {
                    l.SetStrikethrough(true, at)?;
                }
                if let Some(s) = k.size {
                    l.SetFontSize(s.max(1.0), at)?;
                }
            }
        }
        if spacing != 1.0
            && let Ok(l) = l.cast::<IDWriteTextLayout3>()
        {
            let s = DWRITE_LINE_SPACING {
                method: DWRITE_LINE_SPACING_METHOD_PROPORTIONAL,
                height: spacing,
                // The space is below the letters.
                baseline: 1.0,
                ..Default::default()
            };
            // SAFETY: a live layout; `s` outlives the call.
            unsafe { l.SetLineSpacing(&s)? };
        }
        Ok(b)
    }
}

impl Canvas<'_> {
    /// [`Canvas::text_block`] with parts of it in other colors.
    pub fn text_block_colored(
        &mut self,
        b: &TextBlock,
        (x, y): (f32, f32),
        ink: Color,
        parts: &[(usize, usize, Color)],
    ) {
        let paint = |at: DWRITE_TEXT_RANGE, with: Option<&IUnknown>| {
            // SAFETY: a live layout; the brush is one of this frame's target, and taken off
            // the layout again below, before that can be gone.
            let _ = unsafe { b.layout.SetDrawingEffect(with, at) };
        };
        for (from, to, color) in parts {
            // SAFETY: between BeginDraw and EndDraw on a live target; the color outlives the
            // call.
            let brush: Result<ID2D1SolidColorBrush> =
                unsafe { self.rt.CreateSolidColorBrush(&color.d2d(), None) };
            if let Ok(brush) = brush.and_then(|b| b.cast::<IUnknown>()) {
                paint(range(*from, *to), Some(&brush));
            }
        }
        self.text_block(b, x, y, ink);
        for (from, to, _) in parts {
            paint(range(*from, *to), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WEIGHT_NORMAL;

    #[test]
    fn looks_change_the_layout() {
        let r = Renderer::new().unwrap();
        assert!(r.has_font("Segoe UI"));
        assert!(!r.has_font("No such font"));
        let style = || {
            r.text_style("Segoe UI", 14.0, WEIGHT_NORMAL, Align::Leading)
                .unwrap()
                .wrapped()
                .unwrap()
        };
        let text: Vec<u16> = "one two three".encode_utf16().collect();
        let end = text.len();
        let lay = |spacing, parts: &[(usize, usize, Looks)]| {
            r.rich_block(&text, &style(), 400.0, Align::Leading, spacing, parts)
                .unwrap()
        };
        let plain = lay(1.0, &[]);
        let bold = Looks {
            bold: true,
            ..Default::default()
        };
        assert!(lay(1.0, &[(0, end, bold)]).caret(end).x > plain.caret(end).x);
        assert!((lay(2.0, &[]).height() - 2.0 * plain.height()).abs() < 0.5);
        let large = Looks {
            size: Some(28.0),
            ..Default::default()
        };
        assert!(lay(1.0, &[(4, 7, large)]).height() > 1.5 * plain.height());
        // A word longer than the line is broken.
        let long = vec![b'x' as u16; 80];
        let b = r
            .rich_block(&long, &style(), 100.0, Align::Leading, 1.0, &[])
            .unwrap();
        assert!(b.range(0, 80).iter().all(|r| r.right() <= 101.0));
    }
}
