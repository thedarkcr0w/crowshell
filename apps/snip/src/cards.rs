//! The card after a screenshot or after its words were read: click it for the editor.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use crow_render::{Color, Image, Rect};
use crow_theme::{FAINT, MUTED, TEXT};
use crow_win32::Win;

use crate::floating::{Face, Pane, Then, What};

const T_GO: usize = 1;
/// How long it stays.
const STAYS_MS: u32 = 7000;

const WHOLE: u16 = 1;
const CLOSE: u16 = 2;
const FOLDER: u16 = 3;

pub struct Card {
    pub title: String,
    /// Up to three lines.
    pub lines: Vec<String>,
    /// What was taken.
    pub picture: Option<Image>,
    /// The file it is in, which can be shown.
    pub file: Option<PathBuf>,
    /// To be copied once there is a window.
    pub copy: Option<String>,
    /// It was clicked: the file is to be edited.
    pub clicked: Rc<Cell<bool>>,
}

impl Card {
    fn picture_size(&self) -> (f32, f32) {
        let Some((w, h)) = self.picture.as_ref().map(Image::size) else {
            return (0.0, 0.0);
        };
        let (w, h) = (w as f32, h as f32);
        let k = (288.0 / w).min(150.0 / h).min(1.0);
        ((w * k).max(24.0), (h * k).max(16.0))
    }
}

impl Face for Card {
    fn size(&self) -> (f32, f32) {
        let picture = match self.picture {
            Some(_) => self.picture_size().1 + 12.0,
            None => 0.0,
        };
        let text = 34.0 + 19.0 * self.lines.len().min(3) as f32;
        (312.0, picture + text + 14.0)
    }

    fn draw(&mut self, p: &mut Pane<'_, '_>) {
        let (st, card) = (p.st, p.card);
        p.hit(card, WHOLE);
        let mut y = card.y + 12.0;
        if let Some(img) = &self.picture {
            let (w, h) = self.picture_size();
            let r = Rect::new(card.x + (card.w - w) / 2.0, y, w, h);
            p.c.fill_round_rect_image_cover(img, r, 6.0);
            let edge = Color::rgba(255, 255, 255, 0.16);
            p.c.stroke_round_rect(r.inset(0.5, 0.5), 5.5, edge, 1.0);
            y += h;
        } else {
            y -= 6.0;
        }
        let r = Rect::new(card.x + 14.0, y + 5.0, card.w - 96.0, 24.0);
        p.text(&self.title, &st.strong, r, TEXT);
        for (i, l) in self.lines.iter().take(3).enumerate() {
            let y = y + 28.0 + 19.0 * i as f32;
            let r = Rect::new(card.x + 14.0, y, card.w - 28.0, 18.0);
            p.text(l, &st.small, r, if i == 0 { MUTED } else { FAINT });
        }
        let mut x = card.right() - 38.0;
        p.icon(Rect::new(x, y + 4.0, 28.0, 26.0), '\u{E711}', CLOSE);
        if self.file.is_some() {
            x -= 32.0;
            p.icon(Rect::new(x, y + 4.0, 28.0, 26.0), '\u{E838}', FOLDER);
        }
    }

    fn on(&mut self, what: What, win: Win) -> Then {
        match what {
            What::Start => {
                if let Some(t) = self.copy.take()
                    && let Err(e) = crow_win32::clipboard::set_text(win, &t)
                {
                    self.title = "Not copied".into();
                    self.lines = vec![e.message()];
                }
                win.set_timer(T_GO, STAYS_MS);
                Then::Nothing
            }
            What::Timer(T_GO) | What::Click(CLOSE) => Then::Close,
            What::Over(true) => {
                win.kill_timer(T_GO);
                Then::Nothing
            }
            What::Over(false) => {
                win.set_timer(T_GO, STAYS_MS / 2);
                Then::Nothing
            }
            What::Click(FOLDER) => {
                if let Some(f) = &self.file {
                    crate::show_in_files(f);
                }
                Then::Close
            }
            What::Click(WHOLE) => {
                self.clicked.set(self.file.is_some());
                Then::Close
            }
            _ => Then::Nothing,
        }
    }
}
