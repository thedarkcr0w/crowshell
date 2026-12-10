//! What meters are drawn with: arcs, and areas under a graph, both with a gradient.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1/ns-d2d1-d2d1_arc_segment>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1/nf-d2d1-id2d1factory-createstrokestyle(constd2d1_stroke_style_properties__constfloat_uint32_id2d1strokestyle)>

use core::f32::consts::{PI, TAU};

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_FLAT,
    D2D1_CAP_STYLE_ROUND, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, ID2D1Factory, ID2D1LinearGradientBrush,
};
use windows_numerics::Vector2;

use crate::{Canvas, Color};

/// Part of a circle.
#[derive(Clone, Copy, Debug)]
pub struct Arc {
    /// Its middle and radius (to the middle of the line).
    pub center: (f32, f32),
    pub radius: f32,
    /// Where it starts, clockwise from the top, and how far it goes; radians.
    pub from: f32,
    pub sweep: f32,
    pub width: f32,
    /// Round ends.
    pub round: bool,
}

impl Arc {
    /// A point on it, `t` (0 to 1) of the way.
    pub fn at(&self, t: f32) -> (f32, f32) {
        let (s, k) = (self.from + self.sweep * t).sin_cos();
        (
            self.center.0 + s * self.radius,
            self.center.1 - k * self.radius,
        )
    }
}

impl Canvas<'_> {
    fn linear(
        &mut self,
        (from, c0): ((f32, f32), Color),
        (to, c1): ((f32, f32), Color),
    ) -> Option<ID2D1LinearGradientBrush> {
        self.queue(32);
        let stop = |position, c: Color| D2D1_GRADIENT_STOP {
            position,
            color: c.d2d(),
        };
        let stops = [stop(0.0, c0), stop(1.0, c1)];
        let v = |p: (f32, f32)| Vector2 { x: p.0, y: p.1 };
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: v(from),
            endPoint: v(to),
        };
        // SAFETY: live target; the stop array and property struct outlive the calls.
        unsafe {
            let stops = self
                .rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .ok()?;
            self.rt.CreateLinearGradientBrush(&props, None, &stops).ok()
        }
    }

    /// Fills a polygon with a gradient from one point (and color) to another.
    pub fn fill_polygon_linear(
        &mut self,
        points: &[(f32, f32)],
        from: ((f32, f32), Color),
        to: ((f32, f32), Color),
    ) {
        if let Some(g) = self.path(points, true)
            && let Some(b) = self.linear(from, to)
        {
            // SAFETY: between BeginDraw and EndDraw on a live target; live geometry and brush;
            // no opacity brush.
            unsafe { self.rt.FillGeometry(&g, &b, None) };
        }
    }

    /// Draws an arc, `c0` at its top and `c1` at its bottom.
    pub fn arc(&mut self, a: &Arc, c0: Color, c1: Color) {
        let sweep = a.sweep.clamp(0.0, TAU);
        if sweep <= 0.001 || a.radius <= 0.0 {
            return;
        }
        if sweep > TAU - 0.01 && c0 == c1 {
            return self.stroke_ellipse(a.center.0, a.center.1, a.radius, a.radius, c0, a.width);
        }
        // A whole turn ends where it starts, which would be no arc at all.
        let a = Arc {
            sweep: sweep.min(TAU - 0.01),
            ..*a
        };
        let v = |p: (f32, f32)| Vector2 { x: p.0, y: p.1 };
        let segment = D2D1_ARC_SEGMENT {
            point: v(a.at(1.0)),
            size: D2D_SIZE_F {
                width: a.radius,
                height: a.radius,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: match a.sweep > PI {
                true => D2D1_ARC_SIZE_LARGE,
                false => D2D1_ARC_SIZE_SMALL,
            },
        };
        let cap = match a.round {
            true => D2D1_CAP_STYLE_ROUND,
            false => D2D1_CAP_STYLE_FLAT,
        };
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: cap,
            endCap: cap,
            miterLimit: 10.0,
            ..Default::default()
        };
        let (x, y) = a.center;
        let out = a.radius + a.width / 2.0;
        let top = ((x, y - out), c0);
        let Some(brush) = self.linear(top, ((x, y + out), c1)) else {
            return;
        };
        // SAFETY: the render target is live, between BeginDraw and EndDraw; the factory,
        // geometry, sink and stroke style are owned COM references released on drop; the sink
        // is closed before the geometry is drawn (documented order: Open, figures, Close).
        unsafe {
            let Ok(f) = self.rt.GetFactory() else { return };
            let f: ID2D1Factory = f;
            let Ok(g) = f.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = g.Open() else { return };
            sink.BeginFigure(v(a.at(0.0)), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&segment);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_err() {
                return;
            }
            let style = f.CreateStrokeStyle(&props, None).ok();
            self.rt.DrawGeometry(&g, &brush, a.width, style.as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcs_go_clockwise_from_the_top() {
        let a = Arc {
            center: (10.0, 10.0),
            radius: 5.0,
            from: 0.0,
            sweep: PI,
            width: 1.0,
            round: true,
        };
        let near = |p: (f32, f32), q: (f32, f32)| {
            assert!(
                (p.0 - q.0).abs() < 1e-4 && (p.1 - q.1).abs() < 1e-4,
                "{p:?}"
            );
        };
        near(a.at(0.0), (10.0, 5.0));
        near(a.at(0.5), (15.0, 10.0));
        near(a.at(1.0), (10.0, 15.0));
    }
}
