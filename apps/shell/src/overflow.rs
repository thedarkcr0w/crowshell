//! The apps the dock has no room for: the tile with three dots after the last app that has
//! (`layout.rs`) opens a menu of them.

use std::rc::Rc;

use crow_ui::menu::{Entry, Picture};
use crow_win32::Win;

use crate::App;
use crate::layout::Hit;

/// Where the menu's ids start, and end.
const PICK: usize = 8200;
const END: usize = 8300;

impl App {
    /// Opens the menu of the apps that are not on the dock itself.
    pub(crate) fn more_menu(&mut self, win: Win) {
        let l = self.layout(win);
        let Some(anchor) = l.rect_of(Hit::More) else {
            return;
        };
        let dock = &self.dock;
        let hidden = dock.apps.items.get(l.apps.len()..).unwrap_or_default();
        let entries = hidden.iter().take(END - PICK).enumerate().map(|(k, app)| {
            let name = String::from_utf16_lossy(&app.name);
            let icon = dock.icons.get(&app.key).and_then(Option::as_ref);
            let picture = icon
                .and_then(|i| dock.renderer.image_from_pixels(&i.pixels()?, 96.0).ok())
                .map(|i| Picture(Rc::new(i)));
            Entry::Rich {
                id: PICK + k,
                glyph: '\u{E7C4}',
                picture,
                label: match app.windows.len() {
                    0 | 1 => name,
                    n => format!("{name}  \u{B7}  {n} windows"),
                },
                checked: false,
                enabled: true,
            }
        });
        let entries = entries.collect();
        let keys = hidden.iter().map(|a| a.id()).collect();
        self.more_apps = keys;
        self.open_menu(win, anchor, entries);
    }

    /// Whether a picked item was of that menu, and then goes to the app.
    pub(crate) fn more_pick(&mut self, win: Win, id: usize) -> bool {
        if !(PICK..END).contains(&id) {
            return false;
        }
        let Some(key) = self.more_apps.get(id - PICK) else {
            return true;
        };
        // They may have changed since.
        if let Some(i) = self.dock.apps.items.iter().position(|a| a.id() == *key) {
            self.press(win, Hit::App(i));
        }
        true
    }
}
