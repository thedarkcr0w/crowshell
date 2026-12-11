//! Tasks' own settings page: the page it opens on and how often it refreshes, saved in
//! settings.ini (`tasks.start_page`, `tasks.update_ms`).

use crow_render::{Canvas, Rect};
use crow_theme::{ACCENT, MUTED, TEXT};

use crate::chrome::{FIELD, HOVER, LAYER_BORDER};
use crate::view::Page;
use crate::{Hit, Model, utf16};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    StartPage(Page),
    Speed(u32),
}

const SPEEDS: [(u32, &str); 4] = [
    (500, "High (0.5 s)"),
    (1000, "Normal (1 s)"),
    (4000, "Low (4 s)"),
    (0, "Paused"),
];

/// A setting group: title, description, and the choices with their labels and rectangles.
type Group = (&'static str, &'static str, Vec<(Choice, String, Rect)>);

impl Model {
    fn setting_groups(&self, body: Rect) -> Vec<Group> {
        let w = body.w.min(860.0);
        let chips = |y: f32, items: Vec<(Choice, String)>| {
            let mut x = body.x + 20.0;
            let mut row_y = y;
            let mut out = Vec::new();
            for (ch, label) in items {
                let cw = (self.renderer.measure(&utf16(&label), &self.st.button) + 32.0).ceil();
                if x + cw > body.x + w - 20.0 {
                    x = body.x + 20.0;
                    row_y += 40.0;
                }
                out.push((ch, label, Rect::new(x, row_y, cw, 32.0)));
                x += cw + 8.0;
            }
            out
        };
        let pages = Page::NAV
            .iter()
            .map(|p| (Choice::StartPage(*p), p.title().to_string()))
            .collect();
        let speeds = SPEEDS
            .iter()
            .map(|(ms, l)| (Choice::Speed(*ms), l.to_string()))
            .collect();
        let pages = chips(body.y + 62.0, pages);
        // The next card begins under this one, however many lines its choices take.
        let below = pages.last().map_or(body.y, |p| p.2.bottom()) + 20.0 + 16.0;
        vec![
            ("Default start page", "The page Tasks opens on.", pages),
            (
                "Real time update speed",
                "How often figures refresh while the window is visible. Minimized, Tasks reads nothing.",
                chips(below + 62.0, speeds),
            ),
        ]
    }

    pub fn hit_settings(&self, body: Rect, x: f32, y: f32) -> Option<Hit> {
        self.setting_groups(body)
            .into_iter()
            .flat_map(|(_, _, c)| c)
            .find(|(_, _, r)| r.contains(x, y))
            .map(|(c, _, _)| Hit::Setting(c))
    }

    pub fn apply_setting(&mut self, c: Choice) {
        // Read again first: another CrowShell program may have saved since.
        self.settings = crow_config::Settings::load();
        match c {
            Choice::StartPage(p) => self.settings.tasks_start_page = p.key().to_string(),
            Choice::Speed(ms) => self.settings.tasks_update_ms = ms,
        }
        self.status = Some(match self.settings.save() {
            Ok(()) => "Saved".into(),
            Err(e) => format!("Can't save settings: {e}"),
        });
    }

    pub fn draw_settings(&self, c: &mut Canvas<'_>, body: Rect) {
        let st = &self.st;
        let w = body.w.min(860.0);
        let mut card_y = body.y;
        for (title, desc, chips) in self.setting_groups(body) {
            let bottom = chips
                .iter()
                .map(|(_, _, r)| r.bottom())
                .fold(card_y, f32::max);
            let card = Rect::new(body.x, card_y, w, bottom - card_y + 20.0);
            c.fill_round_rect(card, 8.0, FIELD);
            c.stroke_round_rect(card.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);
            c.text(
                &utf16(title),
                &st.section,
                Rect::new(card.x + 20.0, card.y + 12.0, card.w - 40.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(desc),
                &st.small,
                Rect::new(card.x + 20.0, card.y + 34.0, card.w - 40.0, 18.0),
                MUTED,
            );
            for (ch, label, r) in &chips {
                let on = match ch {
                    Choice::StartPage(p) => self.settings.tasks_start_page == p.key(),
                    Choice::Speed(ms) => self.settings.tasks_update_ms == *ms,
                };
                if on {
                    c.fill_round_rect(*r, 16.0, ACCENT);
                } else {
                    c.fill_round_rect(
                        *r,
                        16.0,
                        if self.hover == Some(Hit::Setting(*ch)) {
                            HOVER.with_alpha(0.12)
                        } else {
                            HOVER
                        },
                    );
                    c.stroke_round_rect(r.inset(0.5, 0.5), 15.5, LAYER_BORDER, 1.0);
                }
                c.text(&utf16(label), &st.button, *r, TEXT);
            }
            card_y = card.bottom() + 16.0;
        }
        let about = Rect::new(body.x, card_y, w, 96.0);
        c.fill_round_rect(about, 8.0, FIELD);
        c.stroke_round_rect(about.inset(0.5, 0.5), 7.5, LAYER_BORDER, 1.0);
        c.text(
            &utf16("About"),
            &st.section,
            Rect::new(about.x + 20.0, about.y + 12.0, about.w - 40.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16(&format!(
                "CrowShell Tasks {} · native Direct2D, no web runtime · a refresh reads {} processes in {:.1} ms",
                env!("CARGO_PKG_VERSION"),
                self.sampler.rows.len(),
                self.sampler.last_cost_ms
            )),
            &st.small,
            Rect::new(about.x + 20.0, about.y + 36.0, about.w - 40.0, 18.0),
            MUTED,
        );
        c.text(
            &utf16("Type to search · Tab and arrows · Ctrl+Tab turns pages · Del ends the task · Menu key · F5 refreshes · ←/→ close or open a group"),
            &st.small,
            Rect::new(about.x + 20.0, about.y + 58.0, about.w - 40.0, 18.0),
            MUTED,
        );
    }
}
