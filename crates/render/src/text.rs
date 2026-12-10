//! A block of text laid out once, for editing: where each character is, which one is at a
//! point, and the rectangles of a selection. Positions count UTF-16 units.
//!
//! Microsoft Learn: `IDWriteTextLayout` (`HitTestPoint`, `HitTestTextPosition`,
//! `HitTestTextRange`), `ID2D1RenderTarget::DrawTextLayout`.

use windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_METRICS, IDWriteTextLayout,
};
use windows::core::BOOL;
use windows_numerics::Vector2;

use crate::{Canvas, Color, Rect, Renderer, Result, TextStyle};

pub struct TextBlock {
    pub(crate) layout: IDWriteTextLayout,
    len: usize,
}

impl Renderer {
    /// Lays out `text` in `width` DIPs (wrapping if the style wraps).
    pub fn text_block(&self, text: &[u16], style: &TextStyle, width: f32) -> Result<TextBlock> {
        // SAFETY: `text` and the format are valid for the call, which copies the text.
        let layout = unsafe {
            self.dwrite
                .CreateTextLayout(text, &style.format, width.max(1.0), 100_000.0)?
        };
        Ok(TextBlock {
            layout,
            len: text.len(),
        })
    }
}

impl TextBlock {
    pub fn height(&self) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: a live layout; `m` outlives the call.
        match unsafe { self.layout.GetMetrics(&mut m) } {
            Ok(()) => m.height,
            Err(_) => 0.0,
        }
    }

    /// The caret before the character at `pos`: a rectangle of no width.
    pub fn caret(&self, pos: usize) -> Rect {
        let (mut x, mut y) = (0.0, 0.0);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        let pos = pos.min(self.len) as u32;
        // SAFETY: a live layout; out-pointers outlive the call.
        let r = unsafe {
            self.layout
                .HitTestTextPosition(pos, false, &mut x, &mut y, &mut m)
        };
        match r {
            Ok(()) => Rect::new(x, y, 0.0, m.height),
            Err(_) => Rect::default(),
        }
    }

    /// The position nearest to a point.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: a live layout; out-pointers outlive the call.
        let r = unsafe {
            self.layout
                .HitTestPoint(x, y, &mut trailing, &mut inside, &mut m)
        };
        if r.is_err() {
            return 0;
        }
        let after = if trailing.as_bool() { m.length } else { 0 };
        ((m.textPosition + after) as usize).min(self.len)
    }

    /// What the characters from `from` up to `to` cover, one rectangle per line and run.
    pub fn range(&self, from: usize, to: usize) -> Vec<Rect> {
        let (from, to) = (from.min(self.len), to.min(self.len));
        if from >= to {
            return Vec::new();
        }
        let ask = |v: &mut [DWRITE_HIT_TEST_METRICS], n: &mut u32| {
            // SAFETY: a live layout; the binding passes the buffer's length.
            unsafe {
                self.layout
                    .HitTestTextRange(from as u32, (to - from) as u32, 0.0, 0.0, Some(v), n)
            }
        };
        let mut v = vec![DWRITE_HIT_TEST_METRICS::default(); 64];
        let mut n = 0u32;
        if ask(&mut v, &mut n).is_err() {
            // More lines than fit: `n` says how many.
            v.resize(n as usize, DWRITE_HIT_TEST_METRICS::default());
            if ask(&mut v, &mut n).is_err() {
                return Vec::new();
            }
        }
        v.iter()
            .take(n as usize)
            .map(|m| Rect::new(m.left, m.top, m.width.max(3.0), m.height))
            .collect()
    }
}

impl Canvas<'_> {
    /// Draws a block of text with its top left corner at (`x`, `y`).
    pub fn text_block(&mut self, b: &TextBlock, x: f32, y: f32, c: Color) {
        self.queue(64);
        let brush = self.brush(c);
        // SAFETY: between BeginDraw and EndDraw on a live target; live layout and brush.
        unsafe {
            self.rt.DrawTextLayout(
                Vector2 { x, y },
                &b.layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Align, Renderer, WEIGHT_NORMAL};

    #[test]
    fn finds_characters() {
        let r = Renderer::new().unwrap();
        let style = r
            .text_style("Segoe UI", 14.0, WEIGHT_NORMAL, Align::Leading)
            .unwrap()
            .wrapped()
            .unwrap();
        let text: Vec<u16> = "one\ntwo\n".encode_utf16().collect();
        let b = r.text_block(&text, &style, 200.0).unwrap();
        let (first, second, end) = (b.caret(0), b.caret(4), b.caret(8));
        assert_eq!((first.x, second.x, end.x), (0.0, 0.0, 0.0));
        assert!(second.y > first.y && end.y > second.y, "{second:?} {end:?}");
        assert_eq!(b.at(0.0, second.y + 2.0), 4);
        assert_eq!(b.at(500.0, first.y + 2.0), 3);
        assert_eq!(b.range(0, 7).len(), 2);
        assert!(b.range(3, 3).is_empty());
        assert!(b.height() > second.y + second.h);
    }
}
