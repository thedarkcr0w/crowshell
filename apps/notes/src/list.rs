//! All notes in a list, with a search; and the deleted ones, for as long as they are kept.
//! A process of its own, which only reads the notes: what is to be done with them it tells
//! the one that has them on the screen.

use crow_render::{Backend, Rect, Renderer};
use crow_theme::window::SELECTED;
use crow_theme::{FAINT, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui};
use crow_win32::Hwnd;
use crow_win32::msg::*;

use crate::paper::PAPERS;
use crate::store::{self, KEPT_DAYS, Note, Store};
use crate::when;

/// As [`crate::host::class`].
pub fn class() -> &'static str {
    match store::checking() {
        false => "CrowShell.NotesList",
        true => "CrowShell.NotesListCheck",
    }
}

/// There is something new to read.
pub const CHANGED: u32 = WM_APP + 70;

const SIZE: (f32, f32) = (430.0, 560.0);
const TITLE_H: f32 = 44.0;
const ROW_H: f32 = 58.0;
const HEAD_H: f32 = 40.0;

const SEARCH: Id = (1, 0);
const NEW: Id = (2, 0);
const ROW: u16 = 3;
const BACK: u16 = 4;

pub struct List {
    notes: Vec<Note>,
    /// How many of them are not deleted; those come first.
    there: usize,
    /// What the search left, as indexes of `notes`.
    rows: Vec<usize>,
    search: Field,
    selected: Option<usize>,
    scroll: f32,
}

/// Whether a note has all the words.
fn matches(n: &Note, words: &str) -> bool {
    let text = n.text.to_lowercase();
    words
        .to_lowercase()
        .split_whitespace()
        .all(|w| text.contains(w))
}

/// What is below the title of a note.
fn rest(n: &Note) -> String {
    let mut lines = n.text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut s = String::new();
    // A title that was cut short goes on.
    if let Some(first) = lines.next()
        && let Some((i, _)) = first.char_indices().nth(42)
    {
        s.push_str(first[i..].trim());
    }
    for l in lines {
        if s.len() > 160 {
            break;
        }
        if !s.is_empty() {
            s.push_str("  \u{b7}  ");
        }
        s.push_str(l);
    }
    s
}

impl List {
    pub fn new(store: &Store) -> Self {
        let mut l = Self {
            notes: Vec::new(),
            there: 0,
            rows: Vec::new(),
            search: Field::default(),
            selected: None,
            scroll: 0.0,
        };
        l.read(store);
        l
    }

    fn read(&mut self, store: &Store) {
        self.notes = store.all().cloned().collect();
        self.notes.sort_by_key(|n| std::cmp::Reverse(n.changed));
        self.there = self.notes.len();
        self.notes.extend(store.deleted().into_iter().cloned());
        self.find();
    }

    fn find(&mut self) {
        let words = &self.search.text;
        self.rows = (0..self.notes.len())
            .filter(|i| matches(&self.notes[*i], words))
            .collect();
        self.selected = None;
    }

    /// How high the rows are, with the heading before the deleted ones.
    fn height(&self) -> f32 {
        let deleted = self.rows.iter().any(|i| *i >= self.there);
        self.rows.len() as f32 * ROW_H + if deleted { HEAD_H } else { 0.0 }
    }

    fn tell(&self, args: &str) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        if let Err(e) = crow_win32::shell::run(&exe.to_string_lossy(), args) {
            eprintln!("notes not told: {e}");
        }
    }

    fn open(&self, row: usize) {
        let Some(i) = self.rows.get(row) else { return };
        let how = if *i < self.there {
            "--show"
        } else {
            "--restore"
        };
        self.tell(&format!("{how} {}", self.notes[*i].id));
    }

    fn draw_row(&self, ui: &mut Ui<'_, '_>, row: usize, r: Rect) {
        let st = ui.st;
        let i = self.rows[row];
        let n = &self.notes[i];
        let gone = i >= self.there;
        ui.plate(r, 10.0, (ROW, row), Kind::Flat(false));
        if self.selected == Some(row) {
            ui.c.fill_round_rect(r, 10.0, SELECTED);
        }
        let chip = Rect::new(r.x + 12.0, r.y + 12.0, 30.0, 30.0);
        PAPERS[n.color].chip(ui.c, chip, if gone { 0.45 } else { 1.0 });
        let x = chip.right() + 14.0;
        let right = r.right() - 12.0;
        let back = gone && (ui.hot((ROW, row)) || ui.hot((BACK, row)));
        let time = match n.deleted {
            Some(t) => when::words(t),
            None if n.changed > 0 => when::words(n.changed),
            None => String::new(),
        };
        let wide = if back {
            let w = ui.button_w("Restore");
            let b = Rect::new(right - w, r.y + 11.0, w, 32.0);
            ui.button(b, "Restore", (BACK, row), Kind::Normal);
            w
        } else {
            let w = ui.width(&time, &st.small) + 4.0;
            let t = Rect::new(right - w, r.y + 8.0, w, 20.0);
            ui.text(&time, &st.small_r, t, FAINT);
            w
        };
        let color = if gone { MUTED } else { TEXT };
        let t = Rect::new(x, r.y + 7.0, (right - wide - 12.0 - x).max(0.0), 22.0);
        ui.text(&n.title(), &st.strong, t, color);
        let below = if back { wide + 12.0 } else { 0.0 };
        let t = Rect::new(x, r.y + 28.0, (right - below - x).max(0.0), 20.0);
        ui.text(&rest(n), &st.small, t, MUTED);
    }

    fn draw_rows(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        let st = ui.st;
        if self.rows.is_empty() {
            let words = match self.search.text.is_empty() {
                true => "No notes yet",
                false => "No note says that",
            };
            let r = Rect::new(area.x, area.y + 40.0, area.w, 30.0);
            return ui.text(words, &st.body_c, r, FAINT);
        }
        self.scroll = self.scroll.clamp(0.0, (self.height() - area.h).max(0.0));
        let this = &*self;
        ui.clip(area, |ui| {
            let mut y = area.y - this.scroll;
            let mut before = true;
            for row in 0..this.rows.len() {
                if before && this.rows[row] >= this.there {
                    before = false;
                    let r = Rect::new(area.x + 12.0, y + 8.0, area.w - 24.0, HEAD_H - 10.0);
                    let words = format!("Deleted (kept for {KEPT_DAYS} days)");
                    ui.text(&words, &st.small, r, FAINT);
                    y += HEAD_H;
                }
                let r = Rect::new(area.x, y, area.w, ROW_H - 4.0);
                y += ROW_H;
                if r.bottom() >= area.y && r.y <= area.bottom() {
                    this.draw_row(ui, row, r);
                }
            }
        });
    }
}

impl App for List {
    fn tabs(&self) -> bool {
        true
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        let t = Rect::new(18.0, 4.0, 200.0, 36.0);
        ui.text("Sticky Notes", &st.heading, t, TEXT);
        let y = TITLE_H + 4.0;
        let b = ui.button_w("New note");
        let f = Rect::new(14.0, y, w - 28.0 - b - 8.0, 34.0);
        self.search.draw(ui, f, SEARCH, true, "Search the notes");
        let n = Rect::new(w - 14.0 - b, y, b, 34.0);
        ui.button(n, "New note", NEW, Kind::Normal);
        let top = y + 46.0;
        self.draw_rows(ui, Rect::new(14.0, top, w - 28.0, h - top - 10.0));
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Posted(m) if m.id == CHANGED => self.read(&Store::look()),
            Ev::Focus(true) if cx.win.is_some() => self.read(&Store::look()),
            Ev::Click(NEW) => self.tell("--new"),
            Ev::Click((ROW, i)) if self.rows.get(i).is_some_and(|n| *n < self.there) => {
                self.open(i);
            }
            Ev::Click((BACK, i)) => self.open(i),
            Ev::Down {
                x,
                id: Some(SEARCH),
                button: Button::Left,
                clicks,
                ..
            } => self.search.press(x, clicks, cx),
            Ev::Down {
                id: Some((ROW, i)), ..
            } => {
                self.selected = Some(i);
                return false;
            }
            Ev::Move { x, .. } => return self.search.moved(x, cx),
            Ev::Up { .. } => {
                self.search.release();
                return false;
            }
            Ev::Wheel { notches, .. } => {
                self.scroll -= crow_win32::wheel::by(notches, ROW_H, cx.size.1 - 150.0);
            }
            Ev::Char(c) => {
                if self.search.char(c, cx.win) {
                    self.find();
                }
            }
            Ev::Key(vk) => {
                let n = self.rows.len();
                match vk {
                    k if k == VK_ESCAPE.0 && !self.search.text.is_empty() => {
                        self.search.clear();
                        self.find();
                    }
                    k if k == VK_ESCAPE.0 => cx.close(),
                    k if k == VK_RETURN.0 => self.open(self.selected.unwrap_or(0)),
                    k if k == VK_DOWN.0 && n > 0 => {
                        self.selected = Some(self.selected.map_or(0, |i| (i + 1).min(n - 1)));
                    }
                    k if k == VK_UP.0 && n > 0 => {
                        self.selected = Some(self.selected.map_or(0, |i| i.saturating_sub(1)));
                    }
                    k => return self.search.key(k, cx),
                }
            }
            _ => return false,
        }
        true
    }
}

/// Opens the list, or brings the one there is to the front.
pub fn run() -> crow_win32::Result<()> {
    if let Some(h) = Hwnd::find_by_class(class()) {
        h.activate();
        return Ok(());
    }
    let r = Renderer::new()?;
    let o = app::Options {
        class: class(),
        title: "Sticky Notes".into(),
        size: SIZE,
        min: (320.0, 320.0),
        caption: TITLE_H,
        backend: Backend::Software,
    };
    app::run(o, r, List::new(&Store::look()))
}

pub fn snapshot(out: &str, store: &Store) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    app::snapshot(out, SIZE, &r, &mut List::new(store), |d| {
        d.hover = Some((ROW, 6));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str) -> Note {
        Note {
            text: text.into(),
            ..Note::new()
        }
    }

    #[test]
    fn finds_by_all_words() {
        let mut s = Store::empty();
        s.add(note("Milk and eggs"));
        s.add(note("Call Anna"));
        let gone = s.add(note("old milk"));
        s.bury(gone);
        let mut l = List::new(&s);
        assert_eq!((l.rows.len(), l.there), (3, 2));
        l.search.insert("MILK");
        l.find();
        assert_eq!(l.rows.len(), 2);
        assert!(l.height() > 2.0 * ROW_H);
        l.search.insert(" egg");
        l.find();
        assert_eq!(l.rows.len(), 1);
        assert_eq!(l.notes[l.rows[0]].text, "Milk and eggs");
    }

    #[test]
    fn the_rest_is_what_the_title_left() {
        assert_eq!(rest(&note("a\n\n b \nc")), "b  \u{b7}  c");
        assert_eq!(rest(&note("a")), "");
        let n = note(&"x".repeat(50));
        assert_eq!(rest(&n), "x".repeat(8));
    }
}
