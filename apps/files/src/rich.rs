//! Windows' preview handlers in the preview pane (`crow_win32::previewhost`): where one is
//! registered for the selected file and the pane shows nothing better of it ([`preview`]),
//! its window lies over the pane's picture, made larger. It is asked for when the selection
//! changes, shown when the handler has drawn, hidden at once when the selection moves on or
//! the pane closes, and let go of before the file is renamed, moved or deleted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crow_win32::previewhost::{Colors, Host};
use crow_win32::{Win, dpi};

use crate::{App, RICH_READY, preview};

/// What handlers that take colors draw with: the pane's picture backdrop and its text.
pub const COLORS: Colors = Colors {
    back: 0x0024_2020,
    text: 0x00F7_F5F5,
};

impl App {
    /// Shows the selection with its handler, or hides the handler's window. At paint time,
    /// after the preview was read; `size` is the client's in DIPs.
    pub(crate) fn rich_preview(&mut self, win: Win, size: (f32, f32)) {
        let on = self.model.options.previewers;
        let wanted = match on && self.model.preview_shown() {
            true => self
                .model
                .preview
                .as_ref()
                .and_then(|p| p.handler.map(|h| (p.path.clone(), h))),
            false => None,
        };
        let Some((path, handler)) = wanted else {
            if let Some(Ok(h)) = &mut self.rich {
                h.clear();
            }
            return;
        };
        let host = self.rich.get_or_insert_with(|| {
            win.clip_children();
            Host::new(win, RICH_READY, COLORS).map_err(|_| ())
        });
        let Ok(host) = host else {
            return;
        };
        let a = preview::rich_area(self.model.preview_rect(size));
        // What was typed into the path bar drops down over it.
        let typed = self.model.typed_list(size);
        host.cover(typed.is_some_and(|t| t.right() > a.x && t.y < a.bottom()));
        let d = win.dpi();
        let px = |v: f32| dpi::to_px(v, d);
        let i = preview::INSET;
        host.place(
            px(a.x + i),
            px(a.y + i),
            px(a.right() - i),
            px(a.bottom() - i),
        );
        host.ask(&path, handler);
        let shows = host.shows(&path);
        if let Some(p) = &mut self.model.preview {
            p.rich = shows;
        }
    }

    /// A click on the window itself: the keyboard comes back from the handler's window.
    pub(crate) fn focus_back(&self, win: Win) {
        if let Some(Ok(h)) = &self.rich
            && h.busy()
        {
            h.give_back_focus(win);
        }
    }

    /// `items` are about to be renamed, moved or deleted: a handler that shows one of them
    /// lets go of it first (a moment at most), so that it is not in use.
    pub(crate) fn let_go_of(&mut self, items: &[PathBuf]) {
        let shown = self.model.preview.as_ref().map(|p| p.path.as_path());
        if !shown.is_some_and(|s| items.iter().any(|i| holds(i, s))) {
            return;
        }
        if let Some(Ok(h)) = &mut self.rich {
            h.let_go(Duration::from_millis(300));
        }
        // It is asked for again when the selection changes (or the file comes back).
        if let Some(p) = &mut self.model.preview {
            p.handler = None;
            p.rich = false;
        }
    }
}

/// Whether doing something to `item` touches `shown`: it is it, or a folder it is in.
fn holds(item: &Path, shown: &Path) -> bool {
    shown.starts_with(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_touches_the_file_shown() {
        let shown = Path::new(r"C:\a\b\font.ttf");
        assert!(holds(Path::new(r"C:\a\b\font.ttf"), shown));
        assert!(holds(Path::new(r"C:\a"), shown));
        assert!(!holds(Path::new(r"C:\a\b\font.ttf2"), shown));
        assert!(!holds(Path::new(r"C:\a\c"), shown));
    }

    #[test]
    fn the_handler_has_more_room_than_the_thumbnail() {
        use crow_render::Rect;
        let pane = Rect::new(0.0, 0.0, preview::WIDTH, 800.0);
        let a = preview::rich_area(pane);
        assert!(a.h > preview::THUMB && a.bottom() < pane.bottom() - 150.0);
        // A low pane: the thumbnail's square, never more than the pane.
        let low = Rect::new(0.0, 0.0, preview::WIDTH, 200.0);
        let a = preview::rich_area(low);
        assert!(a.bottom() <= low.bottom() - 16.0 + 0.01, "{a:?}");
        assert!(a.h > 0.0);
    }
}
