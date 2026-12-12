//! CrowShell Character map: every character of a font, by block, by name and by code.
//!
//! Typing searches (a name, a code such as `20AC`, or a character). The arrows move, Enter
//! copies, Shift+Enter types the character into the window behind, a double click collects
//! characters in the line at the bottom. Tab and Shift+Tab go between the search, the
//! characters and the line; Alt+F chooses the font.
//!
//! ```text
//! crowshell-charmap
//! crowshell-charmap --snapshot out.png [search | --fonts]   # CROWSHELL_SNAPSHOT_FONT=Wingdings
//! crowshell-charmap font.ttf                     # a font's file: how it looks, and Install
//! crowshell-charmap --snapshot out.png font.ttf [chars]
//! ```
//!
//! Known gaps: names are Unicode's English ones; the characters a font only has as ligatures
//! or alternates are not listed.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

mod model;
mod viewer;

use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Align, Backend, Color, Rect, Renderer, TextStyle, WEIGHT_NORMAL};
use crow_theme::window::SELECTED;
use crow_theme::{ACCENT, AMBER, FAINT, FONT, MUTED, TEXT};
use crow_ui::app::field::Field;
use crow_ui::app::{self, App, Button, Cx, Ev, Id, Kind, Ui, utf16};
use crow_win32::msg::*;
use crow_win32::toplevel::{self, Eligibility};
use crow_win32::{Hwnd, console, dpi, unicode};

use model::{Block, Kept, Query};

const CLASS: &str = "CrowShell.CharMap";
const SIZE: (f32, f32) = (980.0, 660.0);
const TITLE_H: f32 = 44.0;
const SIDE: f32 = 216.0;
const PANE: f32 = 236.0;
const CELL: f32 = 46.0;
const LINE: f32 = 30.0;

const FIND: Id = (1, 0);
const TEXT_FIELD: Id = (1, 1);
const FONT_FIELD: Id = (1, 2);
const LIST: u16 = 2;
const BLOCK: u16 = 3;
const CHAR: u16 = 4;
const CHOOSE: Id = (5, 0);
const FONT_LINE: u16 = 6;
const COPY: Id = (7, 0);
const INSERT: Id = (7, 1);
const STAR: Id = (7, 2);
const ADD: Id = (7, 3);
const COPY_TEXT: Id = (8, 0);
const INSERT_TEXT: Id = (8, 1);
const CLEAR_TEXT: Id = (8, 2);
const WRITTEN: u16 = 9;
const BAR: Id = (10, 0);
const BLOCK_BAR: Id = (10, 1);
const BEHIND: Id = (11, 0);

const T_INSERT: usize = 1;

/// Which characters are shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Font,
    Recent,
    Favorites,
    Found,
}

/// Where typing goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    Grid,
    Find,
    Text,
}

impl Focus {
    /// Where Tab goes from here, or Shift+Tab.
    fn tab(self, back: bool) -> Self {
        match (self, back) {
            (Self::Find, false) | (Self::Text, true) => Self::Grid,
            (Self::Grid, false) | (Self::Find, true) => Self::Text,
            (Self::Text, false) | (Self::Grid, true) => Self::Find,
        }
    }
}

/// The list of fonts, open.
struct Chooser {
    field: Field,
    scroll: f32,
}

struct Found {
    query: Query,
    chars: Vec<char>,
}

struct Window {
    kept: Kept,
    /// The font's characters, and their blocks.
    all: Vec<char>,
    blocks: Vec<Block>,
    view: View,
    shown: Vec<char>,
    selected: usize,
    scroll: f32,
    block_scroll: f32,
    find: Field,
    text: Field,
    focus: Focus,
    families: Vec<String>,
    chooser: Option<Chooser>,
    found: (Sender<Found>, Receiver<Found>),
    note: Option<String>,
    /// What is typed into the window behind, and which one that is.
    insert: Option<(Hwnd, String)>,
    /// The font in the grid, in the preview, and in the line of what was collected (as
    /// charmap.exe's "Characters to copy" is in the font chosen).
    cell: Option<(String, TextStyle, TextStyle, TextStyle)>,
    // From the last frame:
    columns: usize,
    grid: Rect,
    block_list: Rect,
    /// Dragging one of the scroll bars.
    bar: Option<Id>,
}

/// A name as one reads it: "Latin small letter a".
fn readable(name: &str) -> String {
    let capital = name.contains("CAPITAL LETTER");
    let words = name.split(' ').enumerate().map(|(i, w)| {
        // "Latin capital letter A with grave".
        if capital && w.len() == 1 {
            return w.to_string();
        }
        match w.get(..1) {
            Some(first) if i == 0 => first.to_string() + &w[1..].to_lowercase(),
            _ => w.to_lowercase(),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

impl Window {
    fn new(r: &Renderer, kept: Kept) -> Self {
        let mut a = Self {
            kept,
            all: Vec::new(),
            blocks: Vec::new(),
            view: View::Font,
            shown: Vec::new(),
            selected: 0,
            scroll: 0.0,
            block_scroll: 0.0,
            find: Field::default(),
            text: Field::default(),
            focus: Focus::Find,
            families: Vec::new(),
            chooser: None,
            found: channel(),
            note: None,
            insert: None,
            cell: None,
            columns: 1,
            grid: Rect::new(0.0, 0.0, 0.0, 0.0),
            block_list: Rect::new(0.0, 0.0, 0.0, 0.0),
            bar: None,
        };
        a.set_font(r, a.kept.font.clone());
        a
    }

    fn set_font(&mut self, r: &Renderer, font: String) {
        let ranges = r.font_characters(&font).unwrap_or_default();
        self.all = if font.is_empty() {
            model::everything()
        } else {
            model::characters(&ranges)
        };
        if self.all.is_empty() {
            // It was removed, or has nothing to show.
            self.all = model::everything();
            self.kept.font.clear();
        } else {
            self.kept.font = font;
        }
        self.blocks = model::blocks(&self.all);
        self.block_scroll = 0.0;
        self.cell = None;
        let view = match self.view {
            View::Found => View::Font,
            v => v,
        };
        self.show(view);
    }

    fn show(&mut self, view: View) {
        let now = self.current();
        self.view = view;
        self.shown = match view {
            View::Font => self.all.clone(),
            View::Recent => self.kept.recent.clone(),
            View::Favorites => self.kept.favorites.clone(),
            View::Found => std::mem::take(&mut self.shown),
        };
        self.scroll = 0.0;
        self.selected = now
            .and_then(|c| self.shown.iter().position(|s| *s == c))
            .unwrap_or(0);
        self.reveal();
    }

    fn current(&self) -> Option<char> {
        self.shown.get(self.selected).copied()
    }

    fn save(&mut self) {
        if let Err(e) = self.kept.save() {
            self.note = Some(format!("Not saved: {e}"));
        }
    }

    fn used(&mut self, text: &str) {
        for c in text.chars() {
            self.kept.used(c);
        }
        self.save();
    }

    fn copy(&mut self, cx: &Cx<'_>, text: &str) {
        if text.is_empty() {
            return;
        }
        self.note = Some(if cx.copy(text) {
            "Copied".into()
        } else {
            "Another program holds the clipboard".into()
        });
        self.used(text);
    }

    /// Types `text` into the window behind this one.
    fn insert(&mut self, cx: &Cx<'_>, text: &str) {
        if text.is_empty() {
            return;
        }
        let Some(win) = cx.win else { return };
        let behind = toplevel::enumerate()
            .into_iter()
            .skip_while(|h| *h != win.hwnd())
            .find(|h| !h.is_minimized() && toplevel::eligibility(*h) == Eligibility::Listed);
        let Some(h) = behind else {
            self.note = Some("There is no window behind to type into".into());
            return;
        };
        self.used(text);
        h.activate();
        self.insert = Some((h, text.to_string()));
        cx.timer(T_INSERT, 120); // it takes a moment until it listens
    }

    fn search(&mut self, cx: &Cx<'_>) {
        let Some(query) = Query::parse(&self.find.text) else {
            if self.view == View::Found {
                self.show(View::Font);
            }
            return;
        };
        let (tx, all) = (&self.found.0, self.all.clone());
        cx.work(tx, move || {
            let chars = query.find(&all);
            Some(Found { query, chars })
        });
        if cx.win.is_none() {
            self.take_found();
        }
    }

    fn take_found(&mut self) {
        while let Ok(f) = self.found.1.try_recv() {
            // Something else may have been typed meanwhile.
            if Query::parse(&self.find.text).as_ref() == Some(&f.query) {
                self.view = View::Found;
                self.shown = f.chars;
                self.selected = 0;
                self.scroll = 0.0;
            }
        }
    }

    // --- Scrolling ---

    fn rows(&self) -> usize {
        self.shown.len().div_ceil(self.columns.max(1))
    }

    fn most(&self) -> f32 {
        (self.rows() as f32 * CELL - self.grid.h).max(0.0)
    }

    fn most_blocks(&self) -> f32 {
        (self.blocks.len() as f32 * LINE - self.block_list.h).max(0.0)
    }

    /// Scrolls to what is selected.
    fn reveal(&mut self) {
        if self.grid.h < CELL {
            return; // not drawn yet
        }
        let y = (self.selected / self.columns.max(1)) as f32 * CELL;
        self.scroll = self
            .scroll
            .min(y)
            .max(y + CELL - self.grid.h)
            .clamp(0.0, self.most());
    }

    fn go(&mut self, to: usize) {
        self.selected = to.min(self.shown.len().saturating_sub(1));
        self.note = None;
        self.reveal();
    }

    fn drag_bar(&mut self, y: f32) {
        let part = |r: Rect, most: f32| {
            // The thumb's middle goes where the pointer is.
            let h = (r.h * r.h / (most + r.h)).max(32.0);
            ((y - r.y - h / 2.0) / (r.h - h).max(1.0)).clamp(0.0, 1.0) * most
        };
        match self.bar {
            Some(BAR) => self.scroll = part(self.grid, self.most()),
            Some(BLOCK_BAR) => self.block_scroll = part(self.block_list, self.most_blocks()),
            _ => {}
        }
    }

    /// The block that is on top of the grid now.
    fn block_shown(&self) -> Option<usize> {
        if self.view != View::Font {
            return None;
        }
        let first = (self.scroll / CELL).round() as usize * self.columns;
        self.blocks
            .iter()
            .rposition(|b| b.start / self.columns.max(1) * self.columns <= first)
    }

    // --- The list of fonts ---

    fn fonts_listed(&self) -> Vec<usize> {
        let q = self
            .chooser
            .as_ref()
            .map_or(String::new(), |c| c.field.text.to_lowercase());
        (0..self.families.len())
            .filter(|i| self.families[*i].to_lowercase().contains(&q))
            .collect()
    }

    fn choose(&mut self, r: &Renderer) {
        if self.families.is_empty() {
            let all = r.font_families().unwrap_or_default();
            self.families = all.into_iter().map(|f| f.0).collect();
            self.families.sort_by_key(|f| f.to_lowercase());
        }
        self.chooser = Some(Chooser {
            field: Field::default(),
            scroll: 0.0,
        });
    }

    // --- Drawing ---

    fn draw_side(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (_, h) = ui.size();
        let f = Rect::new(16.0, TITLE_H + 4.0, SIDE - 24.0, 34.0);
        let focused = self.focus == Focus::Find && self.chooser.is_none();
        self.find
            .draw(ui, f, FIND, focused, "Search by name or code");
        let mut y = f.bottom() + 12.0;
        let lists = [
            ('\u{E8D2}', "All characters", View::Font),
            ('\u{E823}', "Recent", View::Recent),
            ('\u{E734}', "Favorites", View::Favorites),
        ];
        for (i, (glyph, name, view)) in lists.into_iter().enumerate() {
            let r = Rect::new(10.0, y, SIDE - 16.0, LINE);
            ui.plate(r, 7.0, (LIST, i), Kind::Flat(self.view == view));
            let g = Rect::new(r.x + 6.0, r.y, 26.0, r.h);
            ui.glyph(glyph, &st.glyph, g, MUTED);
            let t = Rect::new(r.x + 38.0, r.y, r.w - 44.0, r.h);
            ui.text(name, &st.body, t, TEXT);
            y += LINE + 2.0;
        }
        y += 8.0;
        let list = Rect::new(10.0, y, SIDE - 12.0, (h - y - 8.0).max(0.0));
        self.block_list = list;
        self.block_scroll = self.block_scroll.clamp(0.0, self.most_blocks());
        let on = self.block_shown();
        ui.clip(list, |ui| {
            for (i, b) in self.blocks.iter().enumerate() {
                let y = list.y + i as f32 * LINE - self.block_scroll;
                let r = Rect::new(list.x, y, list.w - 10.0, LINE - 2.0);
                if !r.overlaps(&list) {
                    continue;
                }
                let here = on == Some(i);
                ui.plate(r, 7.0, (BLOCK, i), Kind::Flat(here));
                let t = Rect::new(r.x + 10.0, r.y, r.w - 16.0, r.h);
                let color = if here { TEXT } else { MUTED };
                ui.text(&b.name, &st.small, t, color);
            }
        });
        let whole = (self.blocks.len() as f32 * LINE).max(1.0);
        let at = self.block_scroll / self.most_blocks().max(1.0);
        ui.scrollbar(list, at, list.h / whole, BLOCK_BAR);
    }

    fn draw_grid(&mut self, ui: &mut Ui<'_, '_>, area: Rect) {
        self.grid = area;
        self.columns = (((area.w - 14.0) / CELL) as usize).max(1);
        self.scroll = self.scroll.clamp(0.0, self.most());
        let st = ui.st;
        if self.shown.is_empty() {
            let text = match self.view {
                View::Recent => "What you copy is kept here",
                View::Favorites => "The star keeps a character here",
                _ => "Nothing has that name in this font",
            };
            let r = Rect::new(area.x, area.y + 60.0, area.w, 30.0);
            return ui.text(text, &st.body_c, r, FAINT);
        }
        let Some((_, font, ..)) = &self.cell else {
            return;
        };
        let columns = self.columns;
        let cell = (area.w - 14.0) / columns as f32;
        let first = (self.scroll / CELL) as usize;
        let last = ((self.scroll + area.h) / CELL) as usize + 1;
        ui.clip(area, |ui| {
            for i in first * columns..(last * columns).min(self.shown.len()) {
                let (col, row) = (i % columns, i / columns);
                let r = Rect::new(
                    area.x + col as f32 * cell,
                    area.y + row as f32 * CELL - self.scroll,
                    cell - 3.0,
                    CELL - 3.0,
                );
                let id = (CHAR, i);
                ui.hit(r, id);
                let white = |a| Color::rgba(255, 255, 255, a);
                let back = if ui.hot(id) { 0.13 } else { 0.05 };
                ui.c.fill_round_rect(r, 7.0, white(back));
                if i == self.selected {
                    ui.c.fill_round_rect(r, 7.0, SELECTED);
                    let edge = r.inset(0.75, 0.75);
                    ui.c.stroke_round_rect(edge, 6.5, ACCENT, 1.5);
                }
                let mut b = [0u16; 2];
                let t = self.shown[i].encode_utf16(&mut b);
                ui.c.text(t, font, r, TEXT);
            }
        });
        let whole = self.rows() as f32 * CELL;
        let at = self.scroll / self.most().max(1.0);
        ui.scrollbar(area, at, area.h / whole, BAR);
    }

    fn draw_pane(&self, ui: &mut Ui<'_, '_>, x: f32, top: f32) {
        let st = ui.st;
        let Some(c) = self.current() else { return };
        let w = PANE - 20.0;
        let card = Rect::new(x, top, w, 168.0);
        ui.c.fill_round_rect(card, 14.0, Color::rgba(0, 0, 0, 0.22));
        if let Some((_, _, big, _)) = &self.cell {
            let mut b = [0u16; 2];
            let t = c.encode_utf16(&mut b);
            ui.clip(card, |ui| ui.c.text(t, big, card, TEXT));
        }
        let star = Rect::new(card.right() - 38.0, card.y + 6.0, 32.0, 32.0);
        let on = self.kept.favorites.contains(&c);
        let g = if on { '\u{E735}' } else { '\u{E734}' };
        ui.plate(star, 8.0, STAR, Kind::Flat(false));
        let color = if on { AMBER } else { MUTED };
        ui.glyph(g, &st.glyph, star, color);

        let mut y = card.bottom() + 10.0;
        let private = ('\u{E000}'..='\u{F8FF}').contains(&c);
        let name = match unicode::name(c as u32) {
            Some(n) => readable(&n),
            None if private => "A sign of this font's own".into(),
            None => "It has no name".into(),
        };
        let nh = ui.r.measure_height(&utf16(&name), &st.wrap, w).min(54.0);
        ui.text(&name, &st.wrap, Rect::new(x, y, w, nh + 2.0), TEXT);
        y += nh + 8.0;
        for (i, (what, how)) in model::written(c).into_iter().enumerate() {
            let r = Rect::new(x - 6.0, y, w + 6.0, 26.0);
            ui.plate(r, 6.0, (WRITTEN, i), Kind::Flat(false));
            let t = Rect::new(x, y, 70.0, 26.0);
            ui.text(what, &st.small, t, MUTED);
            let t = Rect::new(x + 70.0, y, w - 74.0, 26.0);
            ui.text(&how, &st.body, t, TEXT);
            y += 27.0;
        }
        y += 10.0;
        let half = (w - 8.0) / 2.0;
        let r = Rect::new(x, y, half, 34.0);
        ui.button(r, "Copy", COPY, Kind::Primary);
        let r = Rect::new(x + half + 8.0, y, half, 34.0);
        ui.button(r, "Insert", INSERT, Kind::Normal);
        y += 42.0;
        ui.button(Rect::new(x, y, w, 34.0), "Collect", ADD, Kind::Normal);
        y += 42.0;
        if let Some(n) = &self.note {
            let r = Rect::new(x, y, w, 40.0);
            ui.text(n, &st.wrap, r, AMBER);
        }
    }

    fn draw_chooser(&mut self, ui: &mut Ui<'_, '_>, anchor: Rect) {
        let listed = self.fonts_listed();
        let st = ui.st;
        let (w, h) = ui.size();
        let Some(ch) = &mut self.chooser else { return };
        ui.hit(Rect::new(0.0, 0.0, w, h), BEHIND);
        let r = Rect::new(
            anchor.x,
            anchor.bottom() + 4.0,
            320.0,
            (h - anchor.bottom() - 20.0).min(440.0),
        );
        let shade = Color::rgba(0, 0, 0, 0.5);
        ui.c.shadow(r, 12.0, 8.0, 28.0, shade);
        ui.c.fill_round_rect(r, 12.0, Color::rgba(38, 38, 44, 1.0));
        ui.hit(r, (BEHIND.0, 1));
        let f = Rect::new(r.x + 10.0, r.y + 10.0, r.w - 20.0, 34.0);
        ch.field.draw(ui, f, FONT_FIELD, true, "Find a font");
        let list = Rect::new(
            r.x + 8.0,
            f.bottom() + 8.0,
            r.w - 16.0,
            r.bottom() - f.bottom() - 16.0,
        );
        let lines = listed.len() + 1;
        let most = (lines as f32 * LINE - list.h).max(0.0);
        ch.scroll = ch.scroll.clamp(0.0, most);
        let (scroll, font) = (ch.scroll, self.kept.font.clone());
        ui.clip(list, |ui| {
            for n in 0..lines {
                let y = list.y + n as f32 * LINE - scroll;
                let line = Rect::new(list.x, y, list.w, LINE - 2.0);
                if !line.overlaps(&list) {
                    continue;
                }
                // The first stands for all of them.
                let name = match n {
                    0 => "",
                    _ => self.families[listed[n - 1]].as_str(),
                };
                let id = (FONT_LINE, n);
                ui.plate(line, 7.0, id, Kind::Flat(name == font));
                let t = Rect::new(line.x + 10.0, line.y, line.w - 20.0, line.h);
                let text = if n == 0 {
                    "Any font (all of Unicode)"
                } else {
                    name
                };
                let own = match n {
                    0 => None,
                    _ => {
                        ui.r.text_style(name, 14.0, WEIGHT_NORMAL, Align::Leading)
                            .ok()
                    }
                };
                ui.text(text, own.as_ref().unwrap_or(&st.body), t, TEXT);
            }
        });
    }
}

impl App for Window {
    fn draw(&mut self, ui: &mut Ui<'_, '_>) {
        let st = ui.st;
        let (w, h) = ui.size();
        if self.cell.as_ref().is_none_or(|c| c.0 != self.kept.font) {
            let family = if self.kept.font.is_empty() {
                FONT
            } else {
                &self.kept.font
            };
            let make = |size| ui.r.text_style(family, size, WEIGHT_NORMAL, Align::Center);
            let line = ui.r.text_style(family, 16.0, WEIGHT_NORMAL, Align::Leading);
            self.cell = make(22.0)
                .and_then(|s| s.untrimmed())
                .and_then(|a| Ok((a, make(88.0)?.untrimmed()?, line?)))
                .ok()
                .map(|(a, b, c)| (self.kept.font.clone(), a, b, c));
        }
        let t = Rect::new(18.0, 4.0, 180.0, 36.0);
        ui.text("Character map", &st.heading, t, TEXT);
        // The font.
        let anchor = Rect::new(SIDE + 8.0, 7.0, 260.0, 30.0);
        ui.plate(anchor, 8.0, CHOOSE, Kind::Normal);
        let name = match self.kept.font.as_str() {
            "" => "Any font (all of Unicode)",
            n => n,
        };
        let r = Rect::new(anchor.x + 12.0, anchor.y, anchor.w - 40.0, anchor.h);
        ui.text(name, &st.strong, r, TEXT);
        let g = Rect::new(anchor.right() - 28.0, anchor.y, 20.0, anchor.h);
        ui.glyph('\u{E70D}', &st.glyph_small, g, MUTED);
        let n = Rect::new(anchor.right() + 14.0, anchor.y, 200.0, anchor.h);
        let count = match self.shown.len() {
            1 => "1 character".into(),
            n => format!("{n} characters"),
        };
        ui.text(&count, &st.small, n, MUTED);

        self.draw_side(ui);
        let foot = 52.0;
        let grid = Rect::new(
            SIDE + 8.0,
            TITLE_H + 4.0,
            (w - SIDE - PANE - 16.0).max(CELL),
            (h - TITLE_H - foot - 8.0).max(CELL),
        );
        self.draw_grid(ui, grid);
        self.draw_pane(ui, w - PANE + 4.0, TITLE_H + 4.0);

        // What was collected.
        let y = h - foot + 6.0;
        let field = Rect::new(SIDE + 8.0, y, (w - SIDE - 300.0).max(60.0), 36.0);
        let focused = self.focus == Focus::Text && self.chooser.is_none();
        let hint = "Double-click characters to collect them here";
        match &self.cell {
            Some((.., line)) => self
                .text
                .draw_in(ui, field, TEXT_FIELD, focused, hint, line),
            None => self.text.draw(ui, field, TEXT_FIELD, focused, hint),
        }
        let kind = |k| {
            if self.text.text.is_empty() {
                Kind::Off
            } else {
                k
            }
        };
        let x = field.right() + 8.0;
        let b = |n: f32, bw: f32| Rect::new(x + n, y + 1.0, bw, 34.0);
        ui.button(b(0.0, 84.0), "Copy", COPY_TEXT, kind(Kind::Normal));
        ui.button(b(92.0, 84.0), "Insert", INSERT_TEXT, kind(Kind::Normal));
        ui.button(b(184.0, 84.0), "Clear", CLEAR_TEXT, kind(Kind::Normal));
        if self.chooser.is_some() {
            self.draw_chooser(ui, anchor);
        }
    }

    fn on(&mut self, ev: Ev, cx: &mut Cx<'_>) -> bool {
        match ev {
            Ev::Ready => self.take_found(),
            Ev::Timer(T_INSERT) => {
                cx.stop(T_INSERT);
                if let Some((h, text)) = self.insert.take() {
                    if crow_win32::hwnd::foreground() == Some(h) {
                        crow_win32::input::send_text(&text);
                    } else {
                        self.note = Some("The window behind did not come to the front".into());
                    }
                }
            }
            Ev::Click(CHOOSE) => match self.chooser.take() {
                Some(_) => {}
                None => self.choose(cx.r),
            },
            Ev::Click(BEHIND) => self.chooser = None,
            Ev::Click((FONT_LINE, n)) => {
                let listed = self.fonts_listed();
                let font = match n {
                    0 => String::new(),
                    _ => match listed.get(n - 1) {
                        Some(i) => self.families[*i].clone(),
                        None => return false,
                    },
                };
                self.chooser = None;
                self.set_font(cx.r, font);
                self.save();
                self.search(cx);
            }
            Ev::Click((LIST, i)) => {
                self.find.clear();
                self.show([View::Font, View::Recent, View::Favorites][i.min(2)]);
            }
            Ev::Click((BLOCK, i)) => {
                self.find.clear();
                let start = self.blocks.get(i).map_or(0, |b| b.start);
                self.show(View::Font);
                self.selected = start;
                let row = start / self.columns.max(1);
                self.scroll = (row as f32 * CELL).clamp(0.0, self.most());
                self.focus = Focus::Grid;
            }
            Ev::Click(STAR) => {
                if let Some(c) = self.current() {
                    self.kept.toggle_favorite(c);
                    self.save();
                }
            }
            Ev::Click(COPY) => {
                if let Some(c) = self.current() {
                    self.copy(cx, &c.to_string());
                }
            }
            Ev::Click(INSERT) => {
                if let Some(c) = self.current() {
                    self.insert(cx, &c.to_string());
                }
            }
            Ev::Click(ADD) => {
                if let Some(c) = self.current() {
                    self.text.insert(&c.to_string());
                }
            }
            Ev::Click((WRITTEN, i)) => {
                let how = self
                    .current()
                    .and_then(|c| model::written(c).into_iter().nth(i));
                if let Some((_, how)) = how {
                    let ok = cx.copy(&how);
                    self.note = ok.then(|| format!("Copied {how}"));
                }
            }
            Ev::Click(COPY_TEXT) => {
                let t = self.text.text.clone();
                self.copy(cx, &t);
            }
            Ev::Click(INSERT_TEXT) => {
                let t = self.text.text.clone();
                self.insert(cx, &t);
            }
            Ev::Click(CLEAR_TEXT) => self.text.clear(),
            Ev::Down {
                x,
                y,
                id: Some(id),
                button: Button::Left,
                clicks,
            } => match id {
                FIND => {
                    self.focus = Focus::Find;
                    self.find.press(x, clicks, cx);
                }
                TEXT_FIELD => {
                    self.focus = Focus::Text;
                    match &self.cell {
                        Some((.., line)) => self.text.press_in(x, clicks, cx, line),
                        None => self.text.press(x, clicks, cx),
                    }
                }
                FONT_FIELD => {
                    if let Some(c) = &mut self.chooser {
                        c.field.press(x, clicks, cx);
                    }
                }
                (CHAR, i) => {
                    self.focus = Focus::Grid;
                    self.go(i);
                    if clicks == 2
                        && let Some(c) = self.current()
                    {
                        self.text.to_end();
                        self.text.insert(&c.to_string());
                    }
                }
                BAR | BLOCK_BAR => {
                    self.bar = Some(id);
                    self.drag_bar(y);
                }
                _ => return false,
            },
            Ev::Move { x, y } => {
                if self.bar.is_some() {
                    self.drag_bar(y);
                    return true;
                }
                let chooser = self.chooser.as_mut().map(|c| c.field.moved(x, cx));
                let text = match &self.cell {
                    Some((.., line)) => self.text.moved_in(x, cx, line),
                    None => self.text.moved(x, cx),
                };
                return self.find.moved(x, cx) || text || chooser.unwrap_or(false);
            }
            Ev::Up { .. } | Ev::Leave => {
                self.bar = None;
                self.find.release();
                self.text.release();
                if let Some(c) = &mut self.chooser {
                    c.field.release();
                }
                return false;
            }
            Ev::Wheel { x, notches, .. } => {
                if let Some(c) = &mut self.chooser {
                    c.scroll -= crow_win32::wheel::by(notches, LINE * 3.0, cx.size.1 - 200.0);
                } else if x < SIDE {
                    self.block_scroll -=
                        crow_win32::wheel::by(notches, LINE * 3.0, self.block_list.h);
                } else {
                    self.scroll -= crow_win32::wheel::by(notches, CELL * 2.0, self.grid.h);
                }
            }
            Ev::Char(c) => {
                if let Some(ch) = &mut self.chooser {
                    ch.field.char(c, cx.win);
                    ch.scroll = 0.0;
                    return true;
                }
                match self.focus {
                    Focus::Text => {
                        self.text.char(c, cx.win);
                    }
                    Focus::Grid if c.is_control() => return false,
                    // Typing anywhere searches.
                    _ => {
                        self.focus = Focus::Find;
                        if self.find.char(c, cx.win) {
                            self.search(cx);
                        }
                    }
                }
            }
            Ev::Key(vk) => return self.key(vk, cx),
            _ => return false,
        }
        true
    }
}

impl Window {
    fn key(&mut self, vk: u16, cx: &Cx<'_>) -> bool {
        const VK_C: u16 = 0x43;
        const VK_F: u16 = 0x46;
        if let Some(c) = &mut self.chooser {
            match vk {
                k if k == VK_ESCAPE.0 => self.chooser = None,
                k if k == VK_RETURN.0 => {
                    if let Some(i) = self.fonts_listed().first().copied() {
                        self.chooser = None;
                        self.set_font(cx.r, self.families[i].clone());
                        self.save();
                    }
                }
                k => return c.field.key(k, cx),
            }
            return true;
        }
        if cx.mods.ctrl && vk == VK_F {
            self.focus = Focus::Find;
            self.find.select_all();
            return true;
        }
        // The font, as Windows' Alt+F goes to it.
        if cx.mods.alt && vk == VK_F {
            self.choose(cx.r);
            return true;
        }
        if vk == VK_TAB.0 {
            self.focus = self.focus.tab(cx.mods.shift);
            return true;
        }
        if vk == VK_ESCAPE.0 {
            if self.find.text.is_empty() {
                return false;
            }
            self.find.clear();
            self.search(cx);
            return true;
        }
        let grid = self.focus == Focus::Grid;
        if vk == VK_RETURN.0 || grid && cx.mods.ctrl && vk == VK_C {
            let text = match (self.focus, self.current()) {
                (Focus::Text, _) => self.text.text.clone(),
                (_, Some(c)) => c.to_string(),
                _ => return true,
            };
            if cx.mods.shift && vk == VK_RETURN.0 {
                self.insert(cx, &text);
            } else {
                self.copy(cx, &text);
            }
            return true;
        }
        let (n, last) = (self.columns.max(1), self.shown.len().saturating_sub(1));
        let page = n * ((self.grid.h / CELL) as usize).max(1);
        let at = self.selected;
        let across = match vk {
            k if k == VK_DOWN.0 => Some((at + n).min(last)),
            k if k == VK_UP.0 => Some(at.checked_sub(n).unwrap_or(at)),
            k if k == VK_NEXT.0 => Some((at + page).min(last)),
            k if k == VK_PRIOR.0 => Some(at.saturating_sub(page)),
            _ => None,
        };
        if let Some(to) = across.filter(|_| self.focus != Focus::Text) {
            self.focus = Focus::Grid;
            self.go(to);
            return true;
        }
        if grid {
            let to = match vk {
                k if k == VK_LEFT.0 => at.saturating_sub(1),
                k if k == VK_RIGHT.0 => at + 1,
                k if k == VK_HOME.0 => 0,
                k if k == VK_END.0 => last,
                k if k == VK_BACK.0 => {
                    self.focus = Focus::Find;
                    return true;
                }
                _ => return false,
            };
            self.go(to);
            return true;
        }
        match self.focus {
            Focus::Text => self.text.key(vk, cx),
            _ => {
                let before = self.find.text.clone();
                let used = self.find.key(vk, cx);
                if self.find.text != before {
                    self.search(cx);
                }
                used
            }
        }
    }
}

/// The page of a font's file, in a window of its own.
fn show_font(shot: Option<&str>, font: &str, args: &[String]) -> crow_win32::Result<()> {
    let r = Renderer::new()?;
    let path = viewer::find(font);
    let mut v = match viewer::Viewer::new(&r, &path) {
        Ok(v) => v,
        // Opened from Files: without a word, nothing at all would happen.
        Err(e) if shot.is_none() => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let text = format!(
                "{} is not a font Windows can read. It may be damaged.\n\n{e}",
                name.to_string_lossy()
            );
            crow_win32::shell::message("Character map", &text);
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if let Some(out) = shot {
        return app::snapshot(out, viewer::SIZE, &r, &mut v, |d| {
            if !args.is_empty() {
                d.click((2, 1));
            }
        });
    }
    let o = app::Options {
        class: "CrowShell.FontViewer",
        title: v.title(),
        size: viewer::SIZE,
        min: (560.0, 420.0),
        caption: TITLE_H,
        backend: Backend::Software,
    };
    app::run(o, r, v)
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let shot = app::snapshot_arg(&mut args);
    let go = || -> crow_win32::Result<()> {
        if let Some(font) = args.first().filter(|a| viewer::is_font(a)) {
            return show_font(shot.as_deref(), font, &args[1..]);
        }
        if shot.is_none()
            && let Some(h) = Hwnd::find_by_class(CLASS)
        {
            h.restore();
            h.activate();
            return Ok(());
        }
        let r = Renderer::new()?;
        if let Some(out) = shot {
            let mut a = Window::new(&r, Kept::default());
            a.kept.favorites = vec!['\u{20AC}'];
            a.text = Field::with("\u{2192}\u{20AC}\u{00BD}");
            // Another font, and what was collected of it.
            if let Ok(font) = std::env::var("CROWSHELL_SNAPSHOT_FONT") {
                a.set_font(&r, font);
                let some: String = a.all.iter().skip(30).take(8).collect();
                a.text = Field::with(&some);
            }
            a.text.to_end();
            let what = args.join(" ");
            return app::snapshot(&out, SIZE, &r, &mut a, |d| match what.as_str() {
                "" => {
                    d.tell(Ev::Down {
                        x: 0.0,
                        y: 0.0,
                        id: Some((CHAR, 35)),
                        button: Button::Left,
                        clicks: 1,
                    });
                }
                "--fonts" => d.click(CHOOSE),
                q => d.type_text(q),
            });
        }
        let a = Window::new(&r, Kept::load());
        let o = app::Options {
            class: CLASS,
            title: "Character map".into(),
            size: SIZE,
            min: (720.0, 480.0),
            caption: TITLE_H,
            backend: Backend::Software,
        };
        app::run(o, r, a)
    };
    match go() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_tab_goes_back() {
        for f in [Focus::Find, Focus::Grid, Focus::Text] {
            assert_ne!(f.tab(false), f);
            assert_eq!(f.tab(false).tab(true), f);
        }
        assert_eq!(Focus::Find.tab(false), Focus::Grid);
        assert_eq!(Focus::Grid.tab(false), Focus::Text);
    }

    #[test]
    fn shows_a_font_and_finds_in_it() {
        let r = Renderer::new().unwrap();
        let mut w = Window::new(&r, Kept::default());
        assert!(w.all.len() > 500 && w.blocks.len() > 5);
        w.selected = w.all.iter().position(|c| *c == 'a').unwrap();
        w.kept.favorites = vec!['z', 'a'];
        w.show(View::Favorites);
        assert_eq!(w.current(), Some('a')); // what was selected stays so
        // A font that is gone.
        w.set_font(&r, "No such font".into());
        assert!(w.kept.font.is_empty() && w.all.len() > 10_000);
    }

    #[test]
    fn names_read_well() {
        assert_eq!(readable("EURO SIGN"), "Euro sign");
        let a = readable("LATIN CAPITAL LETTER A WITH GRAVE");
        assert_eq!(a, "Latin capital letter A with grave");
        assert_eq!(readable(""), "");
    }
}
