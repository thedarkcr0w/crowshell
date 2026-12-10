//! Text as a shape: the triangles that fill it and the lines around it, for text that is
//! not flat ([`crate::stage`]).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nf-dwrite-idwritefontface-getglyphrunoutline>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1/nf-d2d1-id2d1geometry-tessellate(constd2d1_matrix_3x2_f__float_id2d1tessellationsink)>

use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN, D2D1_FIGURE_END, D2D1_FILL_MODE, D2D1_PATH_SEGMENT,
    ID2D1SimplifiedGeometrySink, ID2D1SimplifiedGeometrySink_Impl,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_GEOMETRY_SIMPLIFICATION_OPTION_LINES, D2D1_TRIANGLE, ID2D1TessellationSink,
    ID2D1TessellationSink_Impl,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_GLYPH_METRICS,
};
use windows::core::{BOOL, PCWSTR, implement};
use windows_numerics::Vector2;

use crate::{Renderer, Result};

type Point = (f32, f32);

/// Text of which a line is 1 high, with its middle at (0, 0); y goes down.
#[derive(Clone, Default, Debug)]
pub struct Shape {
    pub triangles: Vec<[Point; 3]>,
    /// Closed lines.
    pub outlines: Vec<Vec<Point>>,
    pub width: f32,
}

/// What a sink gathers. Sinks are called on the thread that asks, but COM objects could be
/// called on any.
#[derive(Clone, Default)]
struct Shared<T>(Arc<Mutex<T>>);

impl<T: Default> Shared<T> {
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn take(&self) -> T {
        self.with(std::mem::take)
    }
}

#[implement(ID2D1TessellationSink)]
struct Triangles(Shared<Vec<[Point; 3]>>);

impl ID2D1TessellationSink_Impl for Triangles_Impl {
    fn AddTriangles(&self, list: *const D2D1_TRIANGLE, count: u32) {
        // SAFETY: Direct2D passes `count` triangles, valid for the call.
        let list = unsafe { core::slice::from_raw_parts(list, count as usize) };
        let p = |v: Vector2| (v.x, v.y);
        let all = list.iter().map(|t| [p(t.point1), p(t.point2), p(t.point3)]);
        self.0.with(|v| v.extend(all));
    }

    fn Close(&self) -> Result<()> {
        Ok(())
    }
}

#[implement(ID2D1SimplifiedGeometrySink)]
struct Lines(Shared<Vec<Vec<Point>>>);

impl ID2D1SimplifiedGeometrySink_Impl for Lines_Impl {
    fn SetFillMode(&self, _: D2D1_FILL_MODE) {}

    fn SetSegmentFlags(&self, _: D2D1_PATH_SEGMENT) {}

    fn BeginFigure(&self, start: &Vector2, _: D2D1_FIGURE_BEGIN) {
        self.0.with(|v| v.push(vec![(start.x, start.y)]));
    }

    fn AddLines(&self, points: *const Vector2, count: u32) {
        // SAFETY: Direct2D passes `count` points, valid for the call.
        let points = unsafe { core::slice::from_raw_parts(points, count as usize) };
        let points = points.iter().map(|p| (p.x, p.y));
        self.0.with(|v| v.last_mut().map(|f| f.extend(points)));
    }

    /// Never called: only lines are asked for.
    fn AddBeziers(&self, _: *const D2D1_BEZIER_SEGMENT, _: u32) {}

    fn EndFigure(&self, _: D2D1_FIGURE_END) {}

    fn Close(&self) -> Result<()> {
        Ok(())
    }
}

impl Renderer {
    /// The shape of one line of text in a font that is installed (else Segoe UI).
    pub fn shape(&self, text: &str, family: &str, weight: DWRITE_FONT_WEIGHT) -> Result<Shape> {
        /// How exactly curves are followed, for text 1 high.
        const TOLERANCE: f32 = 0.004;
        let codes: Vec<u32> = text.chars().map(|c| c as u32).collect();
        if codes.is_empty() {
            return Ok(Shape::default());
        }
        let n = codes.len() as u32;
        let triangles: Shared<Vec<[Point; 3]>> = Default::default();
        let outlines: Shared<Vec<Vec<Point>>> = Default::default();
        let width;
        let mut metrics = DWRITE_FONT_METRICS::default();
        // SAFETY: live factories; every buffer has room for all of the text's characters and
        // outlives its call; the sinks are used on this thread only, as the factory is.
        unsafe {
            let mut fonts = None;
            self.dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let fonts = fonts.ok_or_else(crow_win32::Error::empty)?;
            let (mut at, mut found) = (0, BOOL(0));
            for name in [family, "Segoe UI"] {
                let name = crow_win32::wide(name);
                fonts.FindFamilyName(PCWSTR(name.as_ptr()), &mut at, &mut found)?;
                if found.as_bool() {
                    break;
                }
            }
            let face = fonts
                .GetFontFamily(if found.as_bool() { at } else { 0 })?
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?
                .CreateFontFace()?;
            face.GetMetrics(&mut metrics);
            let mut glyphs = vec![0u16; codes.len()];
            face.GetGlyphIndices(codes.as_ptr(), n, glyphs.as_mut_ptr())?;
            let mut sizes = vec![DWRITE_GLYPH_METRICS::default(); codes.len()];
            face.GetDesignGlyphMetrics(glyphs.as_ptr(), n, sizes.as_mut_ptr(), false)?;
            let em = 1.0 / f32::from(metrics.designUnitsPerEm);
            let steps: Vec<f32> = sizes.iter().map(|s| s.advanceWidth as f32 * em).collect();
            width = steps.iter().sum();

            let path = self.d2d.CreatePathGeometry()?;
            let sink = path.Open()?;
            face.GetGlyphRunOutline(
                1.0,
                glyphs.as_ptr(),
                Some(steps.as_ptr()),
                None,
                n,
                false,
                false,
                &sink,
            )?;
            sink.Close()?;
            let t: ID2D1TessellationSink = Triangles(triangles.clone()).into();
            path.Tessellate(None, TOLERANCE, &t)?;
            let l: ID2D1SimplifiedGeometrySink = Lines(outlines.clone()).into();
            path.Simplify(
                D2D1_GEOMETRY_SIMPLIFICATION_OPTION_LINES,
                None,
                TOLERANCE,
                &l,
            )?;
        }
        // The middle of capital letters and of the line is the middle of the shape.
        let dy = metrics.capHeight as f32 / f32::from(metrics.designUnitsPerEm) / 2.0;
        let place = |(x, y): Point| (x - width / 2.0, y + dy);
        let triangles = triangles.take().into_iter();
        let outlines = outlines.take().into_iter();
        Ok(Shape {
            triangles: triangles.map(|t| t.map(place)).collect(),
            outlines: outlines
                .map(|f| f.into_iter().map(place).collect())
                .collect(),
            width,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_have_shapes() {
        let r = Renderer::new().unwrap();
        let s = r.shape("Oi", "Segoe UI", crate::WEIGHT_SEMIBOLD).unwrap();
        // O has an inside, i a dot.
        assert_eq!(s.outlines.len(), 4);
        assert!(s.triangles.len() > 20);
        let area: f32 = s
            .triangles
            .iter()
            .map(|[a, b, c]| ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)).abs() / 2.0)
            .sum();
        assert!((0.1..0.6).contains(&area), "{area}");
        assert!(s.width > 0.5 && s.width < 1.5);
        let empty = r.shape("", "Segoe UI", crate::WEIGHT_NORMAL).unwrap();
        assert!(empty.triangles.is_empty());
        let odd = r.shape("x", "No Such Font", crate::WEIGHT_NORMAL).unwrap();
        assert!(!odd.triangles.is_empty());
    }
}
