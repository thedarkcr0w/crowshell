//! Text that was laid out once, for editors: where each character is, what is at a point.
//! Positions are UTF-16 units.
//! <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nn-dwrite-idwritetextlayout>

use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NONE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_EMERGENCY_BREAK,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteTextLayout,
};
use windows::core::BOOL;
use windows_numerics::Vector2;

use crate::{Canvas, Color, Rect, Renderer, Result, TextStyle};

impl TextStyle {
    /// The same style for an editor: lines `row` high whatever is on them, starting at the
    /// top, tab stops `tab` apart, nothing trimmed.
    pub fn editor(self, row: f32, tab: f32) -> Result<Self> {
        let s = self.untrimmed()?;
        // SAFETY: a live text format owned by this style.
        unsafe {
            s.format
                .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            s.format
                .SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, row, row * 0.77)?;
            s.format.SetIncrementalTabStop(tab.max(1.0))?;
        }
        Ok(s)
    }
}

pub struct TextLayout {
    pub(crate) layout: IDWriteTextLayout,
    pub(crate) len: usize,
}

impl Renderer {
    /// Lays text out, wrapped at `width` if there is one.
    pub fn layout(
        &self,
        text: &[u16],
        style: &TextStyle,
        width: Option<f32>,
    ) -> Result<TextLayout> {
        let w = width.unwrap_or(1.0e6).max(1.0);
        // SAFETY: `text` and the format are valid for the call, which copies both.
        let layout = unsafe {
            let l = self
                .dwrite
                .CreateTextLayout(text, &style.format, w, 1.0e7)?;
            l.SetWordWrapping(match width {
                Some(_) => DWRITE_WORD_WRAPPING_EMERGENCY_BREAK,
                None => DWRITE_WORD_WRAPPING_NO_WRAP,
            })?;
            l
        };
        Ok(TextLayout {
            layout,
            len: text.len(),
        })
    }
}

impl TextLayout {
    /// Width (spaces at the end included) and height.
    pub fn size(&self) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` outlives the call.
        match unsafe { self.layout.GetMetrics(&mut m) } {
            Ok(()) => (m.widthIncludingTrailingWhitespace, m.height),
            Err(_) => (0.0, 0.0),
        }
    }

    /// How many units are on each row.
    pub fn rows(&self) -> Vec<usize> {
        let mut n = 0;
        // SAFETY: first asks how many there are (which fails, saying so), then reads them.
        unsafe {
            let _ = self.layout.GetLineMetrics(None, &mut n);
            let mut v = vec![DWRITE_LINE_METRICS::default(); n.max(1) as usize];
            if self.layout.GetLineMetrics(Some(&mut v), &mut n).is_err() {
                return vec![self.len];
            }
            v.iter().map(|l| l.length as usize).collect()
        }
    }

    fn hit(&self, at: usize) -> (f32, DWRITE_HIT_TEST_METRICS) {
        let (mut x, mut y) = (0.0, 0.0);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        let at = at.min(self.len) as u32;
        // SAFETY: out-pointers outlive the call.
        let _ = unsafe {
            self.layout
                .HitTestTextPosition(at, false, &mut x, &mut y, &mut m)
        };
        (x, m)
    }

    /// Where the caret before unit `at` is; as wide as what follows it.
    pub fn caret(&self, at: usize) -> Rect {
        let (x, m) = self.hit(at);
        Rect::new(x, m.top, m.width, m.height)
    }

    /// The whole character (emoji and accents included) that unit `at` is part of.
    pub fn cluster(&self, at: usize) -> (usize, usize) {
        if at >= self.len {
            return (self.len, self.len);
        }
        let (_, m) = self.hit(at);
        let a = (m.textPosition as usize).min(at);
        (
            a,
            (a + m.length.max(1) as usize)
                .max(at + 1)
                .min(self.len.max(at)),
        )
    }

    /// The unit the caret goes before when clicking at a point.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: out-pointers outlive the call.
        let r = unsafe {
            self.layout
                .HitTestPoint(x, y, &mut trailing, &mut inside, &mut m)
        };
        if r.is_err() {
            return 0;
        }
        let end = if trailing.as_bool() { m.length } else { 0 };
        ((m.textPosition + end) as usize).min(self.len)
    }

    /// What units `a..b` cover.
    pub fn range(&self, a: usize, b: usize) -> Vec<Rect> {
        if a >= b {
            return Vec::new();
        }
        let mut v = vec![DWRITE_HIT_TEST_METRICS::default(); 8];
        loop {
            let mut n = 0;
            let len = (b - a) as u32;
            // SAFETY: `v` and `n` outlive the call.
            let r = unsafe {
                self.layout
                    .HitTestTextRange(a as u32, len, 0.0, 0.0, Some(&mut v), &mut n)
            };
            if r.is_ok() {
                v.truncate(n as usize);
                return v
                    .iter()
                    .map(|m| Rect::new(m.left, m.top, m.width, m.height))
                    .collect();
            }
            if n as usize <= v.len() {
                return Vec::new();
            }
            v.resize(n as usize, DWRITE_HIT_TEST_METRICS::default());
        }
    }
}

impl Canvas<'_> {
    /// Draws laid-out text with its top left at a point.
    pub fn text_layout(&mut self, t: &TextLayout, x: f32, y: f32, c: Color) {
        self.queue(t.len);
        let b = self.brush(c);
        // SAFETY: between BeginDraw and EndDraw on a live target; live layout and brush.
        unsafe {
            self.rt.DrawTextLayout(
                Vector2 { x, y },
                &t.layout,
                b,
                D2D1_DRAW_TEXT_OPTIONS_NONE | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            )
        };
    }
}
