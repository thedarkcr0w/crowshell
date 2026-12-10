//! A paragraph of rich text: fonts, sizes and colors that change within it.
//! <https://learn.microsoft.com/en-us/windows/win32/directwrite/text-formatting-and-layout>

use std::ops::Range;

use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NONE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STYLE_ITALIC, DWRITE_LINE_SPACING, DWRITE_LINE_SPACING_METHOD_PROPORTIONAL,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, IDWriteTextLayout3,
};
use windows::core::{Interface, PCWSTR};
use windows_numerics::Vector2;

use crate::{Canvas, Color, Rect, Renderer, Result, TextLayout, WEIGHT_BOLD, WEIGHT_NORMAL};

/// How a stretch of text looks.
#[derive(Clone, PartialEq, Debug)]
pub struct Run<'a> {
    /// UTF-16 units of the paragraph.
    pub range: Range<usize>,
    pub family: &'a str,
    /// DIPs.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Color,
    /// What is behind it.
    pub back: Option<Color>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RichAlign {
    Left,
    Center,
    Right,
    Justify,
}

/// A paragraph that was laid out. Its places are those of [`RichText::layout`].
pub struct RichText {
    pub layout: TextLayout,
    colors: Vec<(Range<usize>, Color)>,
    backs: Vec<(Range<usize>, Color)>,
}

fn units(r: &Range<usize>) -> DWRITE_TEXT_RANGE {
    DWRITE_TEXT_RANGE {
        startPosition: r.start as u32,
        length: (r.end - r.start) as u32,
    }
}

impl Renderer {
    /// Lays a paragraph out, wrapped at `width`. `runs` cover all of it, the first one also
    /// when there is no text. `spacing` is how far apart lines are (1: as the font has it).
    pub fn rich_text(
        &self,
        text: &[u16],
        runs: &[Run<'_>],
        width: f32,
        align: RichAlign,
        spacing: f32,
    ) -> Result<RichText> {
        let (family, size) = runs
            .first()
            .map_or(("Segoe UI", 12.0), |r| (r.family, r.size));
        let style = self
            .text_style(family, size, WEIGHT_NORMAL, crate::Align::Leading)?
            .untrimmed()?;
        // SAFETY: `text` and the format are valid for the call, which copies both; ranges past
        // the end are allowed and do nothing.
        let layout = unsafe {
            let l = self
                .dwrite
                .CreateTextLayout(text, &style.format, width.max(1.0), 1.0e7)?;
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            l.SetTextAlignment(match align {
                RichAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                RichAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                RichAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                RichAlign::Justify => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
            })?;
            l.SetIncrementalTabStop((size * 3.0).max(1.0))?;
            if (spacing - 1.0).abs() > 0.01
                && let Ok(l3) = l.cast::<IDWriteTextLayout3>()
            {
                let s = DWRITE_LINE_SPACING {
                    method: DWRITE_LINE_SPACING_METHOD_PROPORTIONAL,
                    height: spacing,
                    baseline: spacing,
                    ..Default::default()
                };
                l3.SetLineSpacing(&s)?;
            }
            for r in runs {
                let at = units(&r.range);
                let family = crow_win32::wide(r.family);
                l.SetFontFamilyName(PCWSTR(family.as_ptr()), at)?;
                l.SetFontSize(r.size.max(1.0), at)?;
                if r.bold {
                    l.SetFontWeight(WEIGHT_BOLD, at)?;
                }
                if r.italic {
                    l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, at)?;
                }
                if r.underline {
                    l.SetUnderline(true, at)?;
                }
                if r.strike {
                    l.SetStrikethrough(true, at)?;
                }
            }
            l
        };
        let colored = |f: fn(&Run<'_>) -> Option<Color>| {
            runs.iter()
                .filter(|r| !r.range.is_empty())
                .filter_map(|r| Some((r.range.clone(), f(r)?)))
                .collect()
        };
        Ok(RichText {
            layout: TextLayout {
                layout,
                len: text.len(),
            },
            colors: colored(|r| Some(r.color)),
            backs: colored(|r| r.back),
        })
    }
}

impl Canvas<'_> {
    /// What is behind a paragraph's text: draw it before a selection.
    pub fn rich_back(&mut self, t: &RichText, x: f32, y: f32) {
        for (r, color) in &t.backs {
            for k in t.layout.range(r.start, r.end) {
                self.fill_rect(Rect::new(x + k.x, y + k.y, k.w, k.h), *color);
            }
        }
    }

    /// Draws a paragraph with its top left at a point.
    pub fn rich_text(&mut self, t: &RichText, x: f32, y: f32) {
        self.queue(t.layout.len);
        for (r, color) in &t.colors {
            // SAFETY: a live target and layout; the layout keeps the brush, and the next
            // drawing (on this target or another) gives it new ones.
            unsafe {
                if let Ok(b) = self.rt.CreateSolidColorBrush(&color.d2d(), None) {
                    let _ = t.layout.layout.SetDrawingEffect(&b, units(r));
                }
            }
        }
        let b = self.brush(Color::rgba(0, 0, 0, 1.0));
        // SAFETY: between BeginDraw and EndDraw on a live target; live layout and brush.
        unsafe {
            self.rt.DrawTextLayout(
                Vector2 { x, y },
                &t.layout.layout,
                b,
                D2D1_DRAW_TEXT_OPTIONS_NONE | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            )
        };
    }
}
