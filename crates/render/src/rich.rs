//! A paragraph of rich text: fonts, sizes and colors that change within it, and room in it for
//! what its owner draws (pictures).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/directwrite/text-formatting-and-layout>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nf-dwrite-idwritetextlayout-setinlineobject>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nn-dwrite-idwriteinlineobject>

use std::ops::Range;

use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NONE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_BREAK_CONDITION, DWRITE_BREAK_CONDITION_CAN_BREAK, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_INLINE_OBJECT_METRICS, DWRITE_LINE_METRICS, DWRITE_LINE_SPACING,
    DWRITE_LINE_SPACING_METHOD_PROPORTIONAL, DWRITE_OVERHANG_METRICS,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, IDWriteInlineObject, IDWriteInlineObject_Impl,
    IDWriteTextLayout3, IDWriteTextRenderer,
};
use windows::core::{BOOL, IUnknown, Interface, PCWSTR, Ref, implement};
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

/// Room for something its owner draws, in place of one unit of the text (U+FFFC, say): `w`
/// by `h` DIPs, standing on the line as a letter does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Room {
    pub at: usize,
    pub w: f32,
    pub h: f32,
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
    rooms: Vec<Room>,
}

/// What DirectWrite is given for a [`Room`]: only its size; nothing is drawn in it.
#[implement(IDWriteInlineObject)]
struct Space {
    w: f32,
    h: f32,
}

impl IDWriteInlineObject_Impl for Space_Impl {
    fn Draw(
        &self,
        _: *const core::ffi::c_void,
        _: Ref<IDWriteTextRenderer>,
        _: f32,
        _: f32,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }

    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        Ok(DWRITE_INLINE_OBJECT_METRICS {
            width: self.w,
            height: self.h,
            baseline: self.h,
            supportsSideways: false.into(),
        })
    }

    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        Ok(DWRITE_OVERHANG_METRICS::default())
    }

    fn GetBreakConditions(
        &self,
        before: *mut DWRITE_BREAK_CONDITION,
        after: *mut DWRITE_BREAK_CONDITION,
    ) -> Result<()> {
        // SAFETY: DirectWrite's own out-pointers, valid during this call when they are not
        // null.
        unsafe {
            if !before.is_null() {
                *before = DWRITE_BREAK_CONDITION_CAN_BREAK;
            }
            if !after.is_null() {
                *after = DWRITE_BREAK_CONDITION_CAN_BREAK;
            }
        }
        Ok(())
    }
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
        self.rich_text_with(text, runs, &[], width, align, spacing)
    }

    /// The same, with room in it for what the owner draws ([`RichText::rooms`]).
    pub fn rich_text_with(
        &self,
        text: &[u16],
        runs: &[Run<'_>],
        rooms: &[Room],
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
            for room in rooms.iter().filter(|r| r.at < text.len()) {
                let space: IDWriteInlineObject = Space {
                    w: room.w.max(1.0),
                    h: room.h.max(1.0),
                }
                .into();
                l.SetInlineObject(&space, units(&(room.at..room.at + 1)))?;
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
            rooms: rooms
                .iter()
                .filter(|r| r.at < text.len())
                .copied()
                .collect(),
        })
    }
}

impl RichText {
    /// Where each room is, from the top left of the paragraph: the unit it stands for, and
    /// its place.
    pub fn rooms(&self) -> Vec<(usize, Rect)> {
        if self.rooms.is_empty() {
            return Vec::new();
        }
        let mut n = 0;
        // SAFETY: first asks how many there are (which fails, saying so), then reads them.
        let lines = unsafe {
            let l = &self.layout.layout;
            let _ = l.GetLineMetrics(None, &mut n);
            let mut v = vec![DWRITE_LINE_METRICS::default(); n.max(1) as usize];
            match l.GetLineMetrics(Some(&mut v), &mut n) {
                Ok(()) => {
                    v.truncate(n as usize);
                    v
                }
                Err(_) => Vec::new(),
            }
        };
        self.rooms
            .iter()
            .map(|r| {
                // The line it is on: its top and where its letters stand.
                let (mut start, mut top, mut base) = (0, 0.0, r.h);
                for l in &lines {
                    base = l.baseline;
                    if r.at < start + l.length as usize {
                        break;
                    }
                    start += l.length as usize;
                    top += l.height;
                }
                let x = self.layout.caret(r.at).x;
                (r.at, Rect::new(x, top + base - r.h, r.w, r.h))
            })
            .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Room for a picture: on the line it is on, as tall as it is, standing where the letters
    /// stand.
    #[test]
    fn rooms_stand_on_their_line() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let text: Vec<u16> = "ab\u{FFFC}cd\u{FFFC}".encode_utf16().collect();
        let run = Run {
            range: 0..text.len(),
            family: "Segoe UI",
            size: 16.0,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            color: Color::rgba(0, 0, 0, 1.0),
            back: None,
        };
        let rooms = [
            Room {
                at: 2,
                w: 80.0,
                h: 60.0,
            },
            Room {
                at: 5,
                w: 150.0,
                h: 20.0,
            },
            // Past the end: left out.
            Room {
                at: 9,
                w: 1.0,
                h: 1.0,
            },
        ];
        let t = r
            .rich_text_with(&text, &[run], &rooms, 200.0, RichAlign::Left, 1.0)
            .unwrap();
        let at = t.rooms();
        assert_eq!(at.len(), 2);
        let (a, b) = (at[0].1, at[1].1);
        assert_eq!((at[0].0, a.w, a.h), (2, 80.0, 60.0));
        assert!(a.y >= 0.0 && a.x > 5.0, "{a:?}");
        // The second does not fit beside the first: it is on the next line, below it.
        assert!(b.y >= a.bottom() - 0.5 && b.x < 1.0, "{a:?} {b:?}");
        let (_, h) = t.layout.size();
        assert!((80.0..120.0).contains(&h), "{h}");
    }
}
