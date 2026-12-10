//! Settings > Fonts: every font family, each shown in itself; type to search, click one to
//! see it larger in its weights. "Add fonts" adds some for this user; those can be removed.

use std::cell::RefCell;
use std::collections::HashMap;

use crow_render::{
    Align, Canvas, Rect, Renderer, TextStyle, WEIGHT_BOLD, WEIGHT_NORMAL, WEIGHT_SEMIBOLD,
};
use crow_theme::window::{CARD, CARD_HOVER};
use crow_theme::{ACCENT, FAINT, FONT, MUTED, RED, TEXT};
use crow_win32::Win;
use crow_win32::fonts::{self, UserFont};

use crate::page::{Armed, Note, Page, Worker};

const TOP_H: f32 = 48.0;
const ROW_H: f32 = 58.0;
const OPEN_H: f32 = 236.0;
const GAP: f32 = 5.0;
const SAMPLE: &str = "The quick brown fox jumps over the lazy dog  0123456789";

const FOLDER: usize = usize::MAX;
const ADD: usize = usize::MAX - 2;
/// Removes the family that is open.
const REMOVE: usize = usize::MAX - 3;
const STORE: usize = usize::MAX - 1;

struct Family {
    name: String,
    lower: String,
    faces: u32,
}

pub struct FontsPage {
    families: Vec<Family>,
    /// Indices of the families that match the search.
    shown: Vec<usize>,
    query: String,
    open: Option<usize>,
    /// The fonts this user added.
    own: Vec<UserFont>,
    armed: Armed,
    worker: Worker<(String, bool)>,
    renderer: Renderer,
    name: TextStyle,
    sub: TextStyle,
    button: TextStyle,
    /// Text styles made so far: (family, size in tenths, weight).
    styles: RefCell<HashMap<(usize, u32, i32), Option<TextStyle>>>,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl FontsPage {
    pub fn new(r: &Renderer, win: Option<Win>) -> crow_render::Result<Self> {
        let mut p = Self {
            families: Vec::new(),
            renderer: r.clone(),
            own: Vec::new(),
            armed: Armed::default(),
            worker: Worker::new(win),
            shown: Vec::new(),
            query: String::new(),
            open: None,
            name: r.text_style(FONT, 12.0, WEIGHT_SEMIBOLD, Align::Leading)?,
            sub: r.text_style(FONT, 11.5, WEIGHT_NORMAL, Align::Leading)?,
            button: r.text_style(FONT, 12.0, WEIGHT_SEMIBOLD, Align::Center)?,
            styles: RefCell::new(HashMap::new()),
        };
        p.read()?;
        Ok(p)
    }

    /// Reads the fonts again, as some came or went.
    fn read(&mut self) -> crow_render::Result<()> {
        let family = |(name, faces): (String, u32)| Family {
            lower: name.to_lowercase(),
            name,
            faces,
        };
        self.families = self
            .renderer
            .font_families()?
            .into_iter()
            .map(family)
            .collect();
        self.families.sort_by(|a, b| a.lower.cmp(&b.lower));
        self.own = fonts::of_user();
        self.styles.borrow_mut().clear();
        self.open = None;
        self.search();
        Ok(())
    }

    /// The files of family `i` that this user added.
    fn own_files(&self, i: usize) -> Vec<UserFont> {
        let Some(f) = self.families.get(i) else {
            return Vec::new();
        };
        let has = |u: &&UserFont| u.families.iter().any(|n| n.eq_ignore_ascii_case(&f.name));
        self.own.iter().filter(has).cloned().collect()
    }

    fn remove_button(card: Rect) -> Rect {
        Rect::new(card.x + 16.0, card.bottom() - 48.0, 110.0, 32.0)
    }

    fn add_fonts(&mut self) {
        self.worker.then(|r| {
            let kinds = [("Fonts", fonts::FILES)];
            let chosen = crow_win32::pick::open(None, &kinds, None, true);
            if chosen.is_empty() {
                return;
            }
            let (mut added, mut bad) = (Vec::new(), Vec::new());
            for f in &chosen {
                match fonts::add(f) {
                    Ok(name) => added.push(name),
                    Err(e) => {
                        let file = f.file_name().unwrap_or_default().to_string_lossy();
                        bad.push(format!("{file}: {}", e.message()));
                    }
                }
            }
            added.dedup();
            r.send(match (added.len(), bad.first()) {
                (_, Some(b)) => (format!("Can't add {b}"), true),
                (1, None) => (format!("{} is installed", added[0]), false),
                (n, None) => (format!("{n} fonts are installed"), false),
            });
        });
    }

    fn remove_fonts(&mut self, files: Vec<UserFont>) {
        self.worker.then(move |r| {
            let bad = files.iter().find_map(|f| fonts::remove(f).err());
            r.send(match bad {
                Some(e) => (format!("Can't remove it: {}", e.message()), true),
                None => ("The font is removed".into(), false),
            });
        });
    }

    fn search(&mut self) {
        let q = self.query.to_lowercase();
        self.shown = (0..self.families.len())
            .filter(|&i| self.families[i].lower.contains(&q))
            .collect();
    }

    fn folder_button(area: Rect) -> Rect {
        Rect::new(area.right() - 120.0, area.y + 4.0, 120.0, 34.0)
    }

    fn add_button(area: Rect) -> Rect {
        Rect::new(area.right() - 376.0, area.y + 4.0, 120.0, 34.0)
    }

    fn store_button(area: Rect) -> Rect {
        Rect::new(area.right() - 248.0, area.y + 4.0, 120.0, 34.0)
    }

    /// Calls `f` with each family shown and its card.
    fn rows(&self, area: Rect, mut f: impl FnMut(usize, Rect)) -> f32 {
        let mut y = area.y + TOP_H;
        for &i in &self.shown {
            let h = if self.open == Some(i) { OPEN_H } else { ROW_H };
            f(i, Rect::new(area.x, y, area.w, h));
            y += h + GAP;
        }
        y - area.y
    }

    /// Runs `f` with family `i`'s text style, making it the first time.
    fn with_style(
        &self,
        r: &Renderer,
        i: usize,
        size: f32,
        bold: bool,
        f: impl FnOnce(&TextStyle),
    ) {
        let weight = if bold { WEIGHT_BOLD } else { WEIGHT_NORMAL };
        let key = (i, (size * 10.0) as u32, weight.0);
        let mut styles = self.styles.borrow_mut();
        let style = styles.entry(key).or_insert_with(|| {
            r.text_style(&self.families[i].name, size, weight, Align::Leading)
                .ok()
        });
        if let Some(s) = style {
            f(s);
        }
    }
}

impl Page for FontsPage {
    fn height(&self, area: Rect) -> f32 {
        self.rows(area, |_, _| ())
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        if Self::folder_button(area).contains(x, y) {
            return Some(FOLDER);
        }
        if Self::store_button(area).contains(x, y) {
            return Some(STORE);
        }
        if Self::add_button(area).contains(x, y) {
            return Some(ADD);
        }
        let mut found = None;
        self.rows(area, |i, r| {
            if r.contains(x, y) {
                let remove = self.open == Some(i)
                    && Self::remove_button(r).contains(x, y)
                    && !self.own_files(i).is_empty();
                found = Some(if remove { REMOVE } else { i });
            }
        });
        found
    }

    fn woke(&mut self) -> Note {
        let note = self.worker.take().pop();
        if note.is_some()
            && let Err(e) = self.read()
        {
            return Some((format!("Can't read the fonts: {}", e.message()), true));
        }
        note
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn window(&mut self, win: Win) {
        self.worker.set_window(win);
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        let target = match hit {
            ADD => {
                self.add_fonts();
                return None;
            }
            REMOVE => {
                let files = self.open.map_or(Vec::new(), |i| self.own_files(i));
                if !files.is_empty() && self.armed.click(REMOVE, win) {
                    self.remove_fonts(files);
                }
                return None;
            }
            FOLDER => crow_win32::startup::expand_env(r"%windir%\Fonts"),
            STORE => "https://fonts.google.com/".to_string(),
            i => {
                self.open = (self.open != Some(i)).then_some(i);
                return None;
            }
        };
        crow_win32::shell::open(&target)
            .err()
            .map(|e| (format!("Can't open it: {}", e.message()), true))
    }

    fn searches(&self) -> bool {
        true
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        match c {
            '\u{8}' => {
                self.query.pop();
            }
            '\u{1B}' => self.query.clear(),
            c if c >= ' ' && c != '\u{7F}' => self.query.push(c),
            _ => return None,
        }
        self.search();
        Some(None)
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        // What is being searched for, and how many there are.
        let top = Rect::new(area.x + 2.0, area.y + 4.0, area.w - 390.0, 34.0);
        if self.query.is_empty() {
            let t = format!("{} fonts \u{B7} type to search", self.families.len());
            c.text(&utf16(&t), &self.sub, top, MUTED);
        } else {
            let t = format!(
                "\u{201C}{}\u{201D} \u{B7} {} found",
                self.query,
                self.shown.len()
            );
            c.text(&utf16(&t), &self.name, top, ACCENT);
        }
        for (b, id, label) in [
            (Self::add_button(area), ADD, "Add fonts\u{2026}"),
            (Self::folder_button(area), FOLDER, "Fonts folder"),
            (Self::store_button(area), STORE, "Get more fonts"),
        ] {
            let fill = if hover == Some(id) { CARD_HOVER } else { CARD };
            c.fill_round_rect(b, 8.0, fill);
            c.text(&utf16(label), &self.button, b, TEXT);
        }
        let sample = utf16(SAMPLE);
        self.rows(area, |i, card| {
            if card.bottom() < view.y || card.y > view.bottom() {
                return;
            }
            let f = &self.families[i];
            c.fill_round_rect(card, 10.0, if hover == Some(i) { CARD_HOVER } else { CARD });
            let x = card.x + 18.0;
            let name_w = 210.0_f32.min(card.w * 0.35);
            let at = Rect::new(x, card.y + 10.0, name_w, 20.0);
            c.text(&utf16(&f.name), &self.name, at, TEXT);
            let faces = match f.faces {
                1 => "1 style".to_string(),
                n => format!("{n} styles"),
            };
            let at = Rect::new(x, card.y + 29.0, name_w, 18.0);
            c.text(&utf16(&faces), &self.sub, at, FAINT);
            let sx = x + name_w + 16.0;
            let sw = (card.right() - 16.0 - sx).max(0.0);
            if self.open != Some(i) {
                let at = Rect::new(sx, card.y, sw, card.h);
                self.with_style(r, i, 18.0, false, |s| c.text(&sample, s, at, TEXT));
                return;
            }
            if !self.own_files(i).is_empty() {
                let b = Self::remove_button(card);
                let lit = hover == Some(REMOVE);
                c.fill_round_rect(b, 8.0, if lit { CARD_HOVER } else { CARD });
                let armed = self.armed.is(REMOVE);
                let (label, color) = if armed {
                    ("Click again", RED)
                } else {
                    ("Remove", TEXT)
                };
                c.text(&utf16(label), &self.button, b, color);
            }
            let mut y = card.y + 8.0;
            for (size, bold) in [(14.0, false), (20.0, false), (20.0, true), (32.0, false)] {
                let h = size * 2.1;
                let at = Rect::new(sx, y, sw, h);
                self.with_style(r, i, size, bold, |s| c.text(&sample, s, at, TEXT));
                y += h + 4.0;
            }
        });
    }
}
