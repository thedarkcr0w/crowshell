//! The keyboard's language on the dock, where there is more than one keyboard
//! (`dock.language`): which one the window in front has, a click on it to choose another one,
//! and a moment's pop-up when Win+Space or Alt+Shift changed it. Windows itself changes it
//! with those keys, without Explorer too.

use crow_ui::menu::Entry;
use crow_win32::typing::Layout;
use crow_win32::{Win, hwnd};

use crate::layout::Hit;
use crate::{App, TIMER_LANGUAGE, osd};

/// Menu items: the keyboards.
const PICK: usize = 7100;
const END: usize = 7150;
/// After the keys, until the app has taken the change.
const WAIT_MS: u32 = 120;

/// "EN" of "en-US".
fn short(language: &str) -> Vec<u16> {
    let code = language.split('-').next().unwrap_or(language);
    let code: String = code.chars().take(3).collect();
    code.to_uppercase().encode_utf16().collect()
}

impl App {
    /// Looks again which keyboard is used; `tell`: with a pop-up when it is another one.
    pub(crate) fn refresh_language(&mut self, win: Win, tell: bool) {
        let several = self.settings.language
            && self.measure.is_none()
            && crow_win32::typing::installed().len() > 1;
        crow_win32::winkey::set_languages(several);
        let now = several.then(|| {
            let language = Layout::current().language();
            (
                short(&language),
                crow_win32::region::language_name(&language),
            )
        });
        if now == self.dock.language {
            return;
        }
        let shown = now.is_some() != self.dock.language.is_some();
        self.dock.language = now;
        if shown {
            self.place(win);
        } else {
            self.request_frame(win);
        }
        if let (true, Some((_, name))) = (tell, &self.dock.language) {
            let what = osd::Content::Notice('\u{E765}', name.clone(), "Keyboard".into());
            self.show_osd(win, what);
        }
    }

    /// Keys that change the keyboard were pressed.
    pub(crate) fn language_keys(&self, win: Win) {
        win.set_timer(TIMER_LANGUAGE, WAIT_MS);
    }

    /// The keyboards to choose from.
    pub(crate) fn language_menu(&mut self, win: Win) {
        let me = std::process::id();
        self.language_for = hwnd::foreground()
            .filter(|h| h.process_id() != Some(me))
            .or(self.dock.list.foreground);
        let now = Layout::current();
        let mut entries = vec![Entry::Header("Keyboard".into())];
        for (i, l) in crow_win32::typing::installed().into_iter().enumerate() {
            entries.push(Entry::Rich {
                id: PICK + i,
                glyph: '\u{E765}',
                picture: None,
                label: crow_win32::region::language_name(&l.language()),
                checked: l == now,
                enabled: true,
            });
        }
        if let Some(anchor) = self.layout(win).rect_of(Hit::Language) {
            self.open_menu(win, anchor, entries);
        }
    }

    pub(crate) fn language_pick(&mut self, win: Win, id: usize) -> bool {
        if !(PICK..END).contains(&id) {
            return false;
        }
        let layout = crow_win32::typing::installed().get(id - PICK).copied();
        if let (Some(l), Some(h)) = (layout, self.language_for.take()) {
            l.ask(h);
            h.activate();
            self.language_keys(win);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_is_short() {
        let s = |l| String::from_utf16_lossy(&short(l));
        assert_eq!(
            (s("en-US"), s("de"), s("fil-PH")),
            ("EN".into(), "DE".into(), "FIL".into())
        );
    }
}
