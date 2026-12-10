//! The sidebar: the meters of the PC one below the other at the edge of a display, as in
//! Windows Vista and 7. It is no gadget of its own; each of them can be moved and closed.

use crow_render::{Canvas, Rect};

use crate::gadget::{Gadget, Kind, Kit, Look};
use crate::pictures::Scene;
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
}

/// What the gallery shows of it: a desktop with the sidebar at its edge.
pub struct Preview(Sample);

impl Preview {
    pub fn new(kit: &Kit) -> Self {
        Self(Sample::new(kit))
    }
}

impl Gadget for Preview {
    fn size(&self) -> (f32, f32) {
        let h = self.0.size().1 + 80.0;
        (h * 1.4, h)
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size();
        let all = Rect::new(0.0, 0.0, w, h);
        c.clip(all, |c| Scene::Dusk.draw(c, all));
        c.stroke_round_rect(all, 8.0, crate::gadget::white(0.5), 6.0);
        let at = w - self.0.size().0 - 40.0;
        let mut y = 40.0;
        for g in &self.0.0 {
            // Moved without `set_origin`, which would not be where this is drawn.
            c.moved(at, y, |c| g.draw(c, kit, look));
            y += g.size().1 + GAP;
        }
    }
}
