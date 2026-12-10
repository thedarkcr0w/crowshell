//! The sidebar: the meters of the PC one below the other at the edge of a display, as in
//! Windows Vista and 7. It is no gadget of its own; each of them can be moved and closed.

use crow_render::{Canvas, Rect};

use crate::gadget::{Gadget, Kind, Kit, Look};
use crate::store::Opts;

/// Its name on the command line.
pub const KEY: &str = "sidebar";
/// Between two of them, in DIPs: what [`crate::place::GAP`] is in pixels.
const GAP: f32 = 12.0;

/// What is in it, from the top down, and how large.
pub fn items() -> Vec<(Kind, Opts, u32)> {
    [
        Kind::Cpu,
        Kind::Gpu,
        Kind::Memory,
        Kind::Disk,
        Kind::Network,
    ]
    .map(|k| (k, Opts::default(), 100))
    .into()
}

/// Adds it to the desktop (from another process than the gadgets').
pub fn add() -> crow_win32::Result<()> {
    crate::host::run_sidebar()
}

/// All of it, for a picture.
pub struct Sample(Vec<Box<dyn Gadget>>);

impl Sample {
    pub fn new(kit: &Kit) -> Self {
        Self(
            items()
                .into_iter()
                .map(|(k, opts, _)| k.sample(kit, &opts))
                .collect(),
        )
    }

    pub fn size(&self) -> (f32, f32) {
        let mut all = (0.0f32, -GAP);
        for g in &self.0 {
            let (w, h) = g.size();
            all = (all.0.max(w), all.1 + h + GAP);
        }
        all
    }

    /// With its top left corner at `at`.
    pub fn draw_at(&self, c: &mut Canvas<'_>, kit: &Kit, at: (f32, f32)) {
        let mut y = at.1;
        for g in &self.0 {
            c.set_origin(at.0, y);
            g.draw(c, kit, Look::default());
            y += g.size().1 + GAP;
        }
        c.set_origin(0.0, 0.0);
    }

    /// As small as `r` takes; the origin is where `r` counts from.
    pub fn draw_small(&self, c: &mut Canvas<'_>, kit: &Kit, r: Rect) {
        let (w, h) = self.size();
        let s = (r.w / w).min(r.h / h);
        let x = r.x + (r.w - w * s) / 2.0;
        let mut y = r.y + (r.h - h * s) / 2.0;
        for g in &self.0 {
            c.set_origin(x, y);
            c.scaled((0.0, 0.0), (s, s), |c| g.draw(c, kit, Look::default()));
            y += (g.size().1 + GAP) * s;
        }
        c.set_origin(0.0, 0.0);
    }
}
