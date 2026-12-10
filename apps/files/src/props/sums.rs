//! The Details page (what the shell knows of a picture, song, document or program) and the
//! Checksums page (MD5, SHA-1, SHA-256, worked out on request, and compared).

use std::path::Path;

use crow_render::Rect;
use crow_theme::{ACCENT, FAINT, GREEN, MUTED, RED, TEXT};
use crow_ui::field::Field;
use crow_ui::kit::{Cx, Kind as Look, Ui, button};
use crow_win32::fileinfo::{self, Group};

use super::{Id as Place, Jobs, M, News, Props, failed};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Work,
    Copy(usize),
    Compare,
    /// Copies fact `.1` of group `.0`.
    Fact(usize, usize),
}

#[derive(Default)]
enum State {
    #[default]
    No,
    Working(u64),
    Done([String; 3]),
}

#[derive(Default)]
pub struct Sums {
    pub details: Option<Vec<Group>>,
    state: State,
    size: u64,
    pub compare: Field,
}

const NAMES: [&str; 3] = ["MD5", "SHA-1", "SHA-256"];

/// A checksum as people write it, when it is one: hexadecimal, as long as one of the three.
/// (Pure; unit tested.)
fn checksum(text: &str) -> Option<String> {
    let t: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, ':' | '-'))
        .collect();
    let fits = [32, 40, 64].contains(&t.len()) && t.chars().all(|c| c.is_ascii_hexdigit());
    fits.then(|| t.to_lowercase())
}

impl Sums {
    /// Reads the details, when they have not been read.
    pub fn start(&mut self, jobs: &Jobs, path: &Path) {
        if self.details.is_some() {
            return;
        }
        let path = path.to_path_buf();
        jobs.run(move |tell| {
            tell(News::Details(fileinfo::details(&path)));
        });
    }

    /// A checksum on the clipboard is one to compare with.
    pub fn offer(&mut self, cx: &Cx<'_>) {
        let text = cx.win.and_then(crow_win32::clipboard::get_text);
        if let Some(t) = text.and_then(|t| checksum(&t)) {
            self.compare.set(&t);
        }
    }

    pub fn hashing(&mut self, n: u64) {
        if let State::Working(done) = &mut self.state {
            *done = n;
        }
    }

    pub fn hashed(&mut self, r: Result<Option<[String; 3]>, String>) {
        self.state = match r {
            Ok(Some(h)) => State::Done(h),
            _ => State::No,
        };
    }
}

impl Props {
    pub(super) fn draw_details(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let mut y = top;
        let say = |ui: &mut Ui<'_, '_, Place>, t: &str| {
            let at = Rect::new(M, top, right - M, 24.0);
            ui.text(t, &ui.st.body, at, MUTED);
            top + 30.0
        };
        let Some(groups) = &self.sums.details else {
            return say(ui, "Reading…");
        };
        if groups.is_empty() {
            return say(ui, "Windows knows nothing more about it.");
        }
        let x = M + 170.0;
        for (g, group) in groups.iter().enumerate() {
            if !group.title.is_empty() {
                let at = Rect::new(M, y, right - M, 22.0);
                ui.text(&group.title, &ui.st.strong, at, ACCENT);
                y += 28.0;
            }
            for (i, (name, value)) in group.facts.iter().enumerate() {
                let id = Place::Sums(Id::Fact(g, i));
                let color = if ui.hot(id) { ACCENT } else { TEXT };
                let a = ui.wrapped(name, &ui.st.wrap, Rect::new(M, y, 160.0, 60.0), MUTED);
                let b = ui.wrapped(value, &ui.st.wrap, Rect::new(x, y, right - x, 400.0), color);
                let h = a.max(b);
                ui.hit(Rect::new(M, y, right - M, h), id);
                y += h + 9.0;
            }
            y += 12.0;
        }
        y
    }

    pub(super) fn draw_sums(&mut self, ui: &mut Ui<'_, '_, Place>, top: f32) -> f32 {
        let (w, _) = ui.size();
        let right = w - M;
        let mut y = top;
        let place = Place::Sums;
        let s = &mut self.sums;
        let intro = "A checksum tells whether a file is exactly the one it should be: the same \
                     file always has the same one.";
        let at = Rect::new(M, y, right - M, 60.0);
        y += ui.wrapped(intro, &ui.st.wrap, at, MUTED) + 16.0;
        match &s.state {
            State::No => {
                let b = button(None, "Work them out", place(Id::Work), Look::Primary);
                ui.buttons_left(M, y, 32.0, &[b]);
                y += 48.0;
            }
            State::Working(done) => {
                let part = *done as f32 / s.size.max(1) as f32;
                let t = format!("Reading the file: {:.0} %", part * 100.0);
                let at = Rect::new(M, y, right - M, 20.0);
                ui.text(&t, &ui.st.body, at, MUTED);
                ui.bar(Rect::new(M, y + 26.0, right - M, 6.0), part, ACCENT);
                y += 48.0;
            }
            State::Done(sums) => {
                for (i, (name, sum)) in NAMES.iter().zip(sums).enumerate() {
                    let card = Rect::new(M, y, right - M, if i == 2 { 72.0 } else { 54.0 });
                    ui.card(card);
                    let at = Rect::new(M + 14.0, y + 7.0, 100.0, 18.0);
                    ui.text(name, &ui.st.small, at, MUTED);
                    // The long one in two lines.
                    let half = if i == 2 { 32 } else { sum.len() };
                    for (k, part) in [&sum[..half], &sum[half..]].into_iter().enumerate() {
                        let ly = y + 26.0 + k as f32 * 18.0;
                        let at = Rect::new(M + 14.0, ly, card.w - 60.0, 18.0);
                        ui.text(part, &ui.st.mono, at, TEXT);
                    }
                    let at = Rect::new(card.right() - 40.0, y + (card.h - 30.0) / 2.0, 30.0, 30.0);
                    let b = button(Some('\u{E8C8}'), "", place(Id::Copy(i)), Look::Quiet);
                    ui.button(at, &b);
                    y += card.h + 8.0;
                }
                y += 8.0;
            }
        }
        let at = Rect::new(M, y, right - M, 20.0);
        ui.text("Compare with", &ui.st.body, at, TEXT);
        y += 26.0;
        let id = place(Id::Compare);
        let focused = self.focus == Some(id);
        let at = Rect::new(M, y, right - M, 32.0);
        s.compare
            .draw(ui, at, id, focused, None, "Paste a checksum here");
        y += 42.0;
        let verdict = match (&s.state, checksum(&s.compare.text)) {
            _ if s.compare.text.trim().is_empty() => None,
            (_, None) => Some((FAINT, "That isn't a checksum.".to_string())),
            (State::Done(sums), Some(c)) => Some(match sums.iter().position(|s| *s == c) {
                Some(i) => (GREEN, format!("It is the same: the {} matches.", NAMES[i])),
                None => (RED, "It is different: this is another file.".into()),
            }),
            _ => Some((FAINT, "Work them out to compare.".into())),
        };
        if let Some((color, t)) = verdict {
            let at = Rect::new(M, y, right - M, 20.0);
            ui.text(&t, &ui.st.strong, at, color);
        }
        y + 28.0
    }

    pub(super) fn click_sums(&mut self, id: Id, cx: &Cx<'_>) {
        let text = match id {
            Id::Work => {
                let path = self.first().to_path_buf();
                self.sums.size = std::fs::metadata(&path).map_or(0, |m| m.len());
                self.sums.state = State::Working(0);
                self.jobs.run(move |tell| {
                    let told = std::cell::Cell::new(0u64);
                    let step = 32 << 20;
                    let r = fileinfo::hashes(&path, |n| {
                        if n < told.get() + step {
                            return true;
                        }
                        told.set(n);
                        tell(News::Hashing(n))
                    });
                    tell(News::Hashed(
                        r.map_err(|e| failed("Can't read the file", &e)),
                    ));
                });
                return;
            }
            Id::Compare => return,
            Id::Copy(i) => match &self.sums.state {
                State::Done(s) => s.get(i).cloned(),
                _ => None,
            },
            Id::Fact(g, i) => {
                let group = self.sums.details.as_ref().and_then(|d| d.get(g));
                group.and_then(|g| g.facts.get(i)).map(|f| f.1.clone())
            }
        };
        if let (Some(t), Some(win)) = (text, cx.win) {
            self.note = Some(match crow_win32::clipboard::set_text(win, &t) {
                Ok(()) => ("Copied".into(), false),
                Err(e) => (failed("Can't copy", &e), true),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::checksum;

    #[test]
    fn checksums_as_people_write_them() {
        let md5 = "900150983CD24FB0D6963F7D28E17F72";
        assert_eq!(checksum(md5).as_deref(), Some(&*md5.to_lowercase()));
        assert!(checksum(" 90 01 50 98 3c d2 4f b0 d6 96 3f 7d 28 e1 7f 72 ").is_some());
        assert_eq!(checksum("hello"), None);
        assert_eq!(checksum("90015098"), None);
    }
}
