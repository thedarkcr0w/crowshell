//! Type to look at: text as large as one likes, with its letters apart or together, filled
//! with a gradient, with a soft shadow or a glow; and the round shapes clocks and meters are
//! made of.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite_1/nf-dwrite_1-idwritetextlayout1-setcharacterspacing>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1/nf-d2d1-id2d1rendertarget-drawtextlayout>
//! - <https://learn.microsoft.com/en-us/windows/win32/direct2d/drop-shadow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1_1/nn-d2d1_1-id2d1commandlist>

use core::mem::ManuallyDrop;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_GRADIENT_STOP,
};

use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1Shadow, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_PROPERTY_TYPE_FLOAT, D2D1_PROPERTY_TYPE_VECTOR4,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION,
    D2D1_SHADOW_PROP_COLOR, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1Brush, ID2D1DeviceContext,
    ID2D1GradientStopCollection, ID2D1Image, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
    ID2D1Factory, ID2D1Geometry,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_LINE_METRICS,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, IDWriteTextLayout,
    IDWriteTextLayout1,
};
use windows::core::{BOOL, Interface, PCWSTR};
use windows_numerics::{Matrix3x2, Vector2};

use crate::{Align, Canvas, Color, Pen, Rect, Renderer, Result};

/// How letters look.
#[derive(Clone, PartialEq, Debug)]
pub struct Face {
    pub family: String,
    /// In DIPs.
    pub size: f32,
    /// 100 (thin) to 900 (black); fonts have some of them.
    pub weight: u16,
    /// Added between letters, in DIPs.
    pub spacing: f32,
    /// Digits as wide as each other.
    pub tabular: bool,
    pub italic: bool,
    /// 1 (narrowest) to 9 (widest), 5 is normal.
    pub stretch: u8,
}

impl Face {
    pub fn new(family: &str, size: f32, weight: u16) -> Self {
        Self {
            family: family.into(),
            size,
            weight,
            spacing: 0.0,
            tabular: true,
            italic: false,
            stretch: 5,
        }
    }

    pub fn spaced(self, spacing: f32) -> Self {
        Self { spacing, ..self }
    }

    pub fn slanted(self, italic: bool) -> Self {
        Self { italic, ..self }
    }

    pub fn narrow(self, stretch: u8) -> Self {
        Self { stretch, ..self }
    }
}

/// How a paragraph of several lines is set.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Paragraph {
    pub width: f32,
    pub align: Align,
    /// From one line to the next, in sizes of the letters.
    pub leading: f32,
}

/// Text ready to be drawn.
pub struct Line {
    layout: IDWriteTextLayout,
    /// Advance, without the space after the last letter.
    pub width: f32,
    /// From the first line's top to the last one's bottom.
    pub height: f32,
    /// From the top to the first line's baseline.
    pub baseline: f32,
    /// What the letters cover, from the first letter's place on the baseline.
    pub ink: Rect,
}

impl Renderer {
    /// One line of text, or several with a [`Paragraph`].
    pub fn line(&self, text: &str, face: &Face, par: Option<Paragraph>) -> Result<Line> {
        let family = crow_win32::wide(&face.family);
        let locale = crow_win32::wide("");
        let text: Vec<u16> = text.encode_utf16().collect();
        let all = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: text.len() as u32,
        };
        let style = match face.italic {
            true => DWRITE_FONT_STYLE_ITALIC,
            false => DWRITE_FONT_STYLE_NORMAL,
        };
        const ROOM: f32 = 20_000.0;
        let room = par.map_or(ROOM, |p| p.width.max(1.0));
        // SAFETY: NUL-terminated strings and the text outlive the calls, interfaces are
        // released on drop, and every out-pointer is a local.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT(i32::from(face.weight.clamp(1, 950))),
                style,
                DWRITE_FONT_STRETCH(i32::from(face.stretch.clamp(1, 9))),
                face.size.max(1.0),
                PCWSTR(locale.as_ptr()),
            )?;
            format.SetWordWrapping(match par {
                Some(_) => DWRITE_WORD_WRAPPING_WRAP,
                None => DWRITE_WORD_WRAPPING_NO_WRAP,
            })?;
            if let Some(p) = par {
                format.SetTextAlignment(match p.align {
                    Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                    Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                    Align::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
                })?;
                let h = face.size * p.leading;
                format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, h, h * 0.8)?;
            }
            let layout = self.dwrite.CreateTextLayout(&text, &format, room, ROOM)?;
            if face.tabular {
                let t = self.dwrite.CreateTypography()?;
                t.AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })?;
                layout.SetTypography(&t, all)?;
            }
            let mut extra = 0.0;
            if face.spacing != 0.0 && !text.is_empty() {
                let l: IDWriteTextLayout1 = layout.cast()?;
                l.SetCharacterSpacing(0.0, face.spacing, 0.0, all)?;
                extra = face.spacing;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let mut lines = vec![DWRITE_LINE_METRICS::default(); m.lineCount.max(1) as usize];
            let mut count = 0;
            layout.GetLineMetrics(Some(&mut lines), &mut count)?;
            let baseline = lines[0].baseline;
            // How far the letters reach over the box's edges (or stay within them).
            let o = layout.GetOverhangMetrics()?;
            let (left, top) = (-o.left, -o.top);
            let (right, bottom) = (room + o.right, ROOM + o.bottom);
            Ok(Line {
                layout,
                width: match par {
                    Some(p) => p.width,
                    None => (m.widthIncludingTrailingWhitespace - extra).max(0.0),
                },
                height: m.height,
                baseline,
                ink: Rect::new(
                    left,
                    top - baseline,
                    (right - left).max(0.0),
                    (bottom - top).max(0.0),
                ),
            })
        }
    }

    /// Whether a font family is installed.
    pub fn has_font(&self, family: &str) -> bool {
        let name = crow_win32::wide(family);
        let mut fonts = None;
        let (mut at, mut found) = (0, BOOL(0));
        // SAFETY: live factory; every out-pointer and the name outlive the calls.
        unsafe {
            let got = self.dwrite.GetSystemFontCollection(&mut fonts, false);
            let (Ok(()), Some(fonts)) = (got, fonts) else {
                return false;
            };
            fonts
                .FindFamilyName(PCWSTR(name.as_ptr()), &mut at, &mut found)
                .is_ok()
                && found.as_bool()
        }
    }
}

/// What something is filled with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Paint {
    Flat(Color),
    /// From one color to another, between two points.
    Fade {
        from: (f32, f32),
        to: (f32, f32),
        c0: Color,
        c1: Color,
    },
}

impl Paint {
    /// From top to bottom of a rectangle.
    pub fn down(r: Rect, c0: Color, c1: Color) -> Self {
        Paint::Fade {
            from: (r.x, r.y),
            to: (r.x, r.bottom()),
            c0,
            c1,
        }
    }

    /// From its left to its right.
    pub fn across(r: Rect, c0: Color, c1: Color) -> Self {
        Paint::Fade {
            from: (r.x, r.y),
            to: (r.right(), r.y),
            c0,
            c1,
        }
    }

    /// The same, seen through more.
    pub fn faded(self, a: f32) -> Self {
        let f = |c: Color| c.with_alpha(c.a * a);
        match self {
            Paint::Flat(c) => Paint::Flat(f(c)),
            Paint::Fade { from, to, c0, c1 } => Paint::Fade {
                from,
                to,
                c0: f(c0),
                c1: f(c1),
            },
        }
    }
}

fn v((x, y): (f32, f32)) -> Vector2 {
    Vector2 { x, y }
}

impl Canvas<'_> {
    /// Where drawing calls count from ([`Canvas::set_origin`]).
    pub fn origin(&self) -> (f32, f32) {
        self.origin
    }

    /// Dots per inch of what is drawn on.
    pub fn dpi(&self) -> f32 {
        let (mut x, mut y) = (96.0, 96.0);
        // SAFETY: live target; the out-pointers outlive the call.
        unsafe { self.rt.GetDpi(&mut x, &mut y) };
        x
    }

    fn stops(&mut self, c0: Color, c1: Color) -> Option<ID2D1GradientStopCollection> {
        self.queue(32);
        let stops = [(0.0, c0), (1.0, c1)].map(|(position, c)| D2D1_GRADIENT_STOP {
            position,
            color: c.d2d(),
        });
        // SAFETY: live target; the stops outlive the call.
        unsafe {
            self.rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .ok()
        }
    }

    fn paint_brush(&mut self, p: &Paint) -> Option<ID2D1Brush> {
        match *p {
            Paint::Flat(c) => self.brush(c).cast().ok(),
            Paint::Fade { from, to, c0, c1 } => {
                let stops = self.stops(c0, c1)?;
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: v(from),
                    endPoint: v(to),
                };
                // SAFETY: live target; the properties outlive the call.
                let b = unsafe { self.rt.CreateLinearGradientBrush(&props, None, &stops) };
                b.ok()?.cast().ok()
            }
        }
    }

    /// Draws a line of text: `x` is where it starts, `y` its baseline. Nothing is cut off.
    pub fn line_of_text(&mut self, l: &Line, x: f32, y: f32, p: &Paint) {
        self.queue(64);
        let Some(b) = self.paint_brush(p) else { return };
        let at = v((x, y - l.baseline));
        let colors = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
        // SAFETY: between BeginDraw and EndDraw; live layout and brush.
        unsafe { self.rt.DrawTextLayout(at, &l.layout, &b, colors) };
    }

    /// Rounded rectangles with one paint, which goes on from one to the next.
    pub fn fill_round_rects_paint(&mut self, rects: &[Rect], radius: f32, p: &Paint) {
        let Some(b) = self.paint_brush(p) else { return };
        for r in rects {
            let r = crate::rounded(*r, radius);
            // SAFETY: as above.
            unsafe { self.rt.FillRoundedRectangle(&r, &b) };
        }
    }

    pub fn fill_polygon_paint(&mut self, points: &[(f32, f32)], p: &Paint) {
        let Some(g) = self.path(points, true) else {
            return;
        };
        let Some(b) = self.paint_brush(p) else { return };
        // SAFETY: as above; live geometry.
        unsafe { self.rt.FillGeometry(&g, &b, None) };
    }

    /// A part of a ring, from an angle and so far around (in turns; 0 is up, and it goes
    /// clockwise), with round ends.
    pub fn ring(
        &mut self,
        (cx, cy): (f32, f32),
        r: f32,
        (from, sweep): (f32, f32),
        width: f32,
        c: Color,
    ) {
        if sweep.abs() < 1e-4 {
            return;
        }
        if sweep.abs() >= 0.9999 {
            return self.stroke_ellipse(cx, cy, r, r, c, width);
        }
        let n = ((sweep.abs() * r * 2.5).ceil() as usize).clamp(8, 400);
        let points: Vec<(f32, f32)> = (0..=n)
            .map(|i| {
                let a = (from + sweep * i as f32 / n as f32) * core::f32::consts::TAU;
                (cx + a.sin() * r, cy - a.cos() * r)
            })
            .collect();
        let pen = Pen {
            width,
            round: true,
            ..Pen::default()
        };
        self.stroke(&points, c, pen);
    }

    /// A circle that goes from a color in its middle to another one at its edge.
    pub fn fill_circle_radial(&mut self, at: (f32, f32), r: f32, c0: Color, c1: Color) {
        let Some(stops) = self.stops(c0, c1) else {
            return;
        };
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: v(at),
            gradientOriginOffset: v((0.0, 0.0)),
            radiusX: r,
            radiusY: r,
        };
        let e = D2D1_ELLIPSE {
            point: v(at),
            radiusX: r,
            radiusY: r,
        };
        // SAFETY: live target; the structs outlive the calls.
        unsafe {
            if let Ok(b) = self.rt.CreateRadialGradientBrush(&props, None, &stops) {
                self.rt.FillEllipse(&e, &b);
            }
        }
    }

    /// Runs `f` with drawing clipped to a rounded rectangle.
    pub fn clip_round(&mut self, r: Rect, radius: f32, f: impl FnOnce(&mut Self)) {
        // SAFETY: between BeginDraw and EndDraw; the layer is popped as `f` cannot unwind;
        // the geometry lives until then, and is let go of once.
        unsafe {
            let shape = (|| {
                let factory: ID2D1Factory = self.rt.GetFactory()?;
                let g = factory.CreateRoundedRectangleGeometry(&crate::rounded(r, radius))?;
                g.cast::<ID2D1Geometry>()
            })();
            let Ok(shape) = shape else {
                return self.clip(r, f);
            };
            let p = D2D1_LAYER_PARAMETERS {
                contentBounds: r.d2d(),
                geometricMask: ManuallyDrop::new(Some(shape)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.queue(100);
            self.rt.PushLayer(&p, None);
            f(self);
            self.rt.PopLayer();
            drop(ManuallyDrop::into_inner(p.geometricMask));
        }
    }

    /// Runs `f` with everything it draws moved.
    pub fn moved(&mut self, (dx, dy): (f32, f32), f: impl FnOnce(&mut Self)) {
        self.transformed(Matrix3x2::translation(dx, dy), f);
    }

    /// Runs `f` with everything it draws turned about a point, clockwise, by `turns`.
    /// [`Canvas::set_origin`] must not be called in it.
    pub fn turned(&mut self, about: (f32, f32), turns: f32, f: impl FnOnce(&mut Self)) {
        let (s, k) = (turns * core::f32::consts::TAU).sin_cos();
        let m = Matrix3x2 {
            m11: k,
            m12: s,
            m21: -s,
            m22: k,
            m31: about.0 - about.0 * k + about.1 * s,
            m32: about.1 - about.0 * s - about.1 * k,
        };
        self.transformed(m, f);
    }

    fn transformed(&mut self, m: Matrix3x2, f: impl FnOnce(&mut Self)) {
        let mut before = Matrix3x2::identity();
        // SAFETY: between BeginDraw and EndDraw on a live target; `before` outlives the call.
        unsafe {
            self.rt.GetTransform(&mut before);
            self.rt.SetTransform(&(m * before));
        }
        let glass = self.glass.take();
        f(self);
        self.glass = glass;
        // SAFETY: as above.
        unsafe { self.rt.SetTransform(&before) };
    }

    /// The blurred silhouette of what `f` draws, in one color: a soft shadow (of what is
    /// drawn after it), or a glow. `blur` is how far it spreads. `f` must not call
    /// [`Canvas::set_origin`]. Where effects are not to be had, nothing is drawn.
    pub fn soft(
        &mut self,
        blur: f32,
        offset: (f32, f32),
        c: Color,
        f: impl FnOnce(&mut Canvas<'_>),
    ) {
        self.queue(200); // little is drawn, but dearly
        if let Err(e) = self.try_soft(blur, offset, c, f) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| eprintln!("no soft shadows: {e}"));
        }
    }

    fn try_soft(
        &mut self,
        blur: f32,
        offset: (f32, f32),
        c: Color,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<()> {
        let dc: ID2D1DeviceContext = self.rt.cast()?;
        let c = c.resolved();
        let color = [c.r, c.g, c.b, c.a];
        // SAFETY: live context; everything is made by its device and released on drop; the
        // list is recorded on a context of its own (BeginDraw and EndDraw are paired, as `f`
        // cannot unwind) and closed before it is drawn; property data have the types' sizes.
        unsafe {
            let side = dc
                .GetDevice()?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let list = side.CreateCommandList()?;
            side.SetTarget(&list);
            side.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let (mut dx, mut dy) = (96.0, 96.0);
            dc.GetDpi(&mut dx, &mut dy);
            side.SetDpi(dx, dy);
            let rt: ID2D1RenderTarget = side.cast()?;
            let brush = side.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?;
            side.BeginDraw();
            f(&mut Canvas::new(&rt, &brush, self.target_id, self.size));
            side.EndDraw(None, None)?;
            list.Close()?;
            let shadow = dc.CreateEffect(&CLSID_D2D1Shadow)?;
            shadow.SetInput(0, &list, true);
            shadow.SetValue(
                D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32,
                D2D1_PROPERTY_TYPE_FLOAT,
                &(blur / 3.0).max(0.1).to_ne_bytes(),
            )?;
            let bytes: Vec<u8> = color.iter().flat_map(|v| v.to_ne_bytes()).collect();
            shadow.SetValue(
                D2D1_SHADOW_PROP_COLOR.0 as u32,
                D2D1_PROPERTY_TYPE_VECTOR4,
                &bytes,
            )?;
            let image: ID2D1Image = shadow.GetOutput()?;
            let to = v(offset);
            dc.DrawImage(
                &image,
                Some(&to),
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_measured() {
        let r = Renderer::new().unwrap();
        let face = Face::new("Segoe UI", 100.0, 300);
        let plain = r.line("10:24", &face, None).unwrap();
        let apart = r.line("10:24", &face.spaced(10.0), None).unwrap();
        // Four gaps: none after the last letter.
        assert!((apart.width - plain.width - 40.0).abs() < 1.0);
        // Digits stand on the baseline, and are some 70 high.
        assert!(plain.ink.bottom().abs() < 3.0, "{:?}", plain.ink);
        assert!((60.0..80.0).contains(&plain.ink.h), "{:?}", plain.ink);
        let p = Paragraph {
            width: 100.0,
            align: Align::Center,
            leading: 1.2,
        };
        let small = Face::new("Segoe UI", 30.0, 400);
        let many = r.line("one two three four", &small, Some(p)).unwrap();
        assert!(many.height > 70.0);
        assert!(r.has_font("Segoe UI") && !r.has_font("No Such Font"));
    }

    #[test]
    fn shadows_are_soft() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let p = r
            .pixels(60, 60, 96, |c| {
                c.soft(9.0, (0.0, 0.0), Color::rgba(255, 0, 0, 1.0), |c| {
                    let square = Rect::new(20.0, 20.0, 20.0, 20.0);
                    c.fill_rect(square, Color::rgba(255, 255, 255, 1.0))
                });
            })
            .unwrap();
        let at = |x: usize, y: usize| p.data[(y * 60 + x) * 4 + 3];
        assert!(at(30, 30) > 200, "{}", at(30, 30));
        assert!((5..200).contains(&at(17, 30)), "{}", at(17, 30));
        assert!(at(2, 2) < 5);
    }
}
