//! Desktop mode: what is made on the desktop, or dropped there, lies at that place.

use std::path::PathBuf;

use crate::App;

impl App {
    /// The one that is selected, which was just made.
    pub(crate) fn land_selected(&mut self) {
        let made = self.model.selected_entry().map(|e| e.path.clone());
        self.land(&made.into_iter().collect::<Vec<_>>());
    }

    /// What was just made goes where it was made (a place in the window, DIPs).
    pub(crate) fn land(&mut self, made: &[PathBuf]) {
        let Some((x, y)) = self.landing.take().filter(|_| self.model.desktop) else {
            return;
        };
        let m = &mut self.model;
        let at = |p: &PathBuf| (0..m.view.len()).find(|&k| m.path_at(k) == Some(p));
        let mut moved: Vec<usize> = made.iter().filter_map(at).collect();
        moved.sort_unstable();
        let Some(first) = moved.first().and_then(|k| m.desk.cells.get(*k)) else {
            return;
        };
        let by = (x - first.x - first.w / 2.0, y - first.y - first.h / 2.0);
        m.change_desk(|desk, items| desk.move_by(&moved, by, items));
    }
}
