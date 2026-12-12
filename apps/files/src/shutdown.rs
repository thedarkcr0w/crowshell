//! Alt+F4 on the desktop: what is to become of the PC, as Windows asks it there.

use crow_render::Rect;
use crow_theme::window::{CARD_HOVER, SELECTED};
use crow_theme::{MUTED, RED, TEXT};
use crow_ui::kit::{Cx, Kind, Ui, button};
use crow_ui::view::{self, View};
use crow_win32::msg::{VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP};
use crow_win32::{Hwnd, session};

const CLASS: &str = "CrowShell.ShutDown";
const SIZE: (f32, f32) = (440.0, 440.0);
const M: f32 = 22.0;
const BAR: f32 = 40.0;
const ROW: f32 = 52.0;

type Act = fn() -> crow_win32::Result<()>;

/// What there is to choose from, the last one first chosen.
const CHOICES: [(char, &str, &str, Act); 5] = [
    (
        '\u{E748}',
        "Switch user",
        "Everything stays open for when you come back",
        session::switch_user,
    ),
    (
        '\u{F3B1}',
        "Sign out",
        "Closes all apps, and shows the sign-in screen",
        session::sign_out,
    ),
    (
        '\u{E708}',
        "Sleep",
        "Everything stays open; it takes little power, and wakes up quickly",
        session::sleep,
    ),
    (
        '\u{E777}',
        "Restart",
        "Closes all apps, turns the PC off and on again",
        session::restart,
    ),
    (
        '\u{E7E8}',
        "Shut down",
        "Closes all apps and turns the PC off",
        session::shut_down,
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Id {
    Choice(usize),
    Ok,
    Cancel,
}

struct Ask {
    chosen: usize,
    wrong: Option<String>,
}

impl Ask {
    fn new() -> Self {
        Self {
            chosen: CHOICES.len() - 1,
            wrong: None,
        }
    }

    fn go(&mut self, cx: &Cx<'_>) {
        match (CHOICES[self.chosen].3)() {
            Ok(()) => close(cx),
            Err(e) => self.wrong = Some(format!("It can't: {}", e.message().trim_end())),
        }
    }
}

fn close(cx: &Cx<'_>) {
    if let Some(w) = cx.win {
        w.close();
    }
}

impl View for Ask {
    type Id = Id;

    fn bar(&self) -> f32 {
        BAR
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_, Id>) {
        let (w, h) = ui.size();
        let at = Rect::new(M, BAR + 2.0, w - 2.0 * M, 28.0);
        ui.text("What should the PC do?", &ui.st.title, at, TEXT);
        let mut y = at.bottom() + 12.0;
        for (i, (glyph, name, sub, _)) in CHOICES.iter().enumerate() {
            let r = Rect::new(M - 8.0, y, w - 2.0 * M + 16.0, ROW);
            if i == self.chosen {
                ui.c.fill_round_rect(r, 10.0, SELECTED);
            } else if ui.hot(Id::Choice(i)) {
                ui.c.fill_round_rect(r, 10.0, CARD_HOVER);
            }
            ui.hit(r, Id::Choice(i));
            let g = Rect::new(r.x + 10.0, r.y, 32.0, r.h);
            ui.glyph(*glyph, &ui.st.glyph, g, TEXT);
            let x = g.right() + 10.0;
            let wide = r.right() - x - 10.0;
            let line = Rect::new(x, r.y + 7.0, wide, 20.0);
            ui.text(name, &ui.st.strong, line, TEXT);
            let line = Rect::new(x, r.y + 27.0, wide, 18.0);
            ui.text(sub, &ui.st.small, line, MUTED);
            y += ROW + 2.0;
        }
        if let Some(t) = &self.wrong {
            let at = Rect::new(M, y + 4.0, w - 2.0 * M, 18.0);
            ui.text(t, &ui.st.small, at, RED);
        }
        let all = [
            button(None, CHOICES[self.chosen].1, Id::Ok, Kind::Primary),
            button(None, "Cancel", Id::Cancel, Kind::Normal),
        ];
        ui.buttons_right(w - M, h - M - 34.0, 34.0, &all);
    }

    fn press(&mut self, id: Option<Id>, double: bool, cx: &Cx<'_>) {
        if let (Some(Id::Choice(_)), true) = (id, double) {
            self.go(cx);
        }
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Choice(i) => self.chosen = i,
            Id::Ok => self.go(cx),
            Id::Cancel => close(cx),
        }
    }

    /// The choices are one place for Tab, which the arrows go through.
    fn stops(&self, id: Id) -> bool {
        !matches!(id, Id::Choice(_))
    }

    fn key(&mut self, vk: u16, _ctrl: bool, _shift: bool, cx: &Cx<'_>) -> bool {
        match vk {
            k if k == VK_ESCAPE.0 => close(cx),
            k if k == VK_RETURN.0 => self.go(cx),
            k if k == VK_UP.0 => self.chosen = self.chosen.saturating_sub(1),
            k if k == VK_DOWN.0 => self.chosen = (self.chosen + 1).min(CHOICES.len() - 1),
            _ => return false,
        }
        true
    }
}

/// `--shut-down`: the window, one at a time.
pub fn run() -> crow_win32::Result<()> {
    if let Some(w) = Hwnd::find_by_class(CLASS) {
        w.activate();
        return Ok(());
    }
    view::run(CLASS, "Shut down", SIZE, Ask::new())
}

pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    view::snapshot(path, SIZE, Ask::new())
}
