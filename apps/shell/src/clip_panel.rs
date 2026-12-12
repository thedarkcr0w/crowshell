//! Clipboard history (replaces Windows' Win+V panel): what was copied since the dock started,
//! as cards with the text or a picture, newest first and pinned items first. Typing filters,
//! Up/Down select, Enter or a click pastes into the window the user came from, Delete removes,
//! the pin keeps an item (and saves pinned text), Clear all empties the rest.
//!
//! Its own window and handler. The history is shared with the dock ([`Shared`]); each side
//! borrows it only briefly inside its own handler. The dock posts [`SHOW`]; the panel posts
//! [`PASTE`] (with the item's id) and [`CLOSED`] back.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use crow_render::{Align, Canvas, Color, Image, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crate::clip_history::{Content, History, Item};

pub const SHOW: u32 = WM_APP + 100;
/// Posted to the dock: paste the item whose id is `wparam`.
pub const PASTE: u32 = WM_APP + 101;
pub const CLOSED: u32 = WM_APP + 102;
pub const HIDE: u32 = WM_APP + 103;
const FRAME: u32 = WM_APP + 104;
/// To the dock: something that was copied is read.
pub const COPIED: u32 = WM_APP + 105;

const W: f32 = 380.0;
const H: f32 = 520.0;
const PAD: f32 = 14.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const LIST_Y: f32 = 104.0;
const FOOT_H: f32 = 34.0;
const TEXT_CARD: f32 = 58.0;
const IMAGE_CARD: f32 = 132.0;
const GAP: f32 = 8.0;

pub type Shared = Rc<RefCell<History>>;

pub struct Request {
    /// Where it opens.
    pub spot: crate::place::Spot,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Card(u64),
    Pin(u64),
    Remove(u64),
    ClearAll,
}

struct Styles {
    title: TextStyle,
    body: TextStyle,
    meta: TextStyle,
    search: TextStyle,
    glyph: TextStyle,
    small_glyph: TextStyle,
    button: TextStyle,
    empty: TextStyle,
}

pub struct Panel {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    mailbox: Mailbox,
    history: Shared,
    renderer: Renderer,
    st: Styles,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    visible: bool,
    hover: Option<Hit>,
    query: String,
    selected: usize,
    scroll: f32,
    thumbs: HashMap<u64, Option<Image>>,
    frame_pending: bool,
    /// Where "now" is for "3 min ago" (fixed in snapshots).
    now: Option<Instant>,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn ago(at: Instant, now: Instant) -> String {
    let s = now.saturating_duration_since(at).as_secs();
    match s {
        0..=44 => "just now".into(),
        45..=3599 => format!("{} min ago", (s / 60).max(1)),
        _ => format!("{} h ago", s / 3600),
    }
}

/// A card's text: the first lines, tabs as spaces, trimmed.
fn preview(t: &str) -> String {
    let lines: Vec<&str> = t
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .take(3)
        .collect();
    let s = lines.join("\n").replace('\t', "    ");
    if s.chars().count() > 400 {
        s.chars().take(400).collect::<String>() + "…"
    } else {
        s
    }
}

impl Panel {
    pub fn new(mailbox: Mailbox, history: Shared) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            halves: Halves::default(),
            st: Styles {
                title: r.text_style(FONT_DISPLAY, 17.0, S, Align::Leading)?,
                body: r.text_style(FONT, 12.5, N, Align::Leading)?.wrapped()?,
                meta: r.text_style(FONT, 11.0, N, Align::Leading)?,
                search: r.text_style(FONT, 12.5, N, Align::Leading)?,
                glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
                small_glyph: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
                button: r.text_style(FONT, 12.0, S, Align::Center)?,
                empty: r.text_style(FONT, 12.5, N, Align::Center)?.wrapped()?,
            },
            renderer: r,
            mailbox,
            history,
            surface: None,
            appear: Default::default(),
            reply_to: None,
            rect: None,
            visible: false,
            hover: None,
            query: String::new(),
            selected: 0,
            scroll: 0.0,
            thumbs: HashMap::new(),
            frame_pending: false,
            now: None,
        })
    }

    fn list_area() -> Rect {
        Rect::new(
            MARGIN + PAD,
            MARGIN + LIST_Y,
            W - 2.0 * PAD,
            H - LIST_Y - FOOT_H - 6.0,
        )
    }

    fn clear_button() -> Rect {
        Rect::new(MARGIN + W - PAD - 84.0, MARGIN + 16.0, 84.0, 30.0)
    }

    /// Text cards grow with their preview: one to three lines (long lines wrap, about 44
    /// characters each).
    fn card_h(item: &Item) -> f32 {
        match &item.content {
            Content::Text(t) => {
                let lines: usize = preview(t)
                    .lines()
                    .map(|l| l.chars().count().div_ceil(44).max(1))
                    .sum();
                TEXT_CARD + 18.0 * (lines.clamp(1, 3) as f32 - 1.0)
            }
            Content::Image { .. } => IMAGE_CARD,
        }
    }

    /// Cards of the current view with their rectangles (before clipping to the list).
    fn layout<'a>(&self, items: &[&'a Item]) -> Vec<(&'a Item, Rect)> {
        let area = Self::list_area();
        let mut y = area.y - self.scroll;
        items
            .iter()
            .map(|&i| {
                let h = Self::card_h(i);
                let r = Rect::new(area.x, y, area.w, h);
                y += h + GAP;
                (i, r)
            })
            .collect()
    }

    fn content_height(items: &[&Item]) -> f32 {
        items.iter().map(|i| Self::card_h(i) + GAP).sum::<f32>() - GAP
    }

    fn pin_rect(card: Rect) -> Rect {
        Rect::new(card.right() - 60.0, card.y + 6.0, 26.0, 26.0)
    }

    fn remove_rect(card: Rect) -> Rect {
        Rect::new(card.right() - 32.0, card.y + 6.0, 26.0, 26.0)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if Self::clear_button().contains(x, y) {
            return Some(Hit::ClearAll);
        }
        if !Self::list_area().contains(x, y) {
            return None;
        }
        let history = self.history.borrow();
        let items = history.view(&self.query);
        for (item, r) in self.layout(&items) {
            if r.contains(x, y) {
                if Self::pin_rect(r).contains(x, y) {
                    return Some(Hit::Pin(item.id));
                }
                if Self::remove_rect(r).contains(x, y) {
                    return Some(Hit::Remove(item.id));
                }
                return Some(Hit::Card(item.id));
            }
        }
        None
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        self.reply_to = Some(req.reply_to);
        self.query.clear();
        self.selected = 0;
        self.scroll = 0.0;
        self.hover = None;
        let d = req.spot.fit(win, W, H);
        let w = dpi::to_px(W + 2.0 * MARGIN, d);
        let h = dpi::to_px(H + 2.0 * MARGIN, d);
        self.rect = Some(req.spot.window(w, h, dpi::to_px(MARGIN, d)));
        self.visible = true;
        self.appear.begin(win, req.spot.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("clipboard: activation refused");
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.thumbs = HashMap::new(); // made again from the history
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        self.ensure_thumbs();
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("clipboard draw failed: {e}");
        }
    }

    fn ensure_thumbs(&mut self) {
        let history = self.history.borrow();
        for item in history.view("") {
            if let Content::Image { thumb, .. } = &item.content {
                self.thumbs.entry(item.id).or_insert_with(|| {
                    thumb
                        .as_ref()
                        .and_then(|t| self.renderer.image_from_pixels(&t.pixels()?, 96.0).ok())
                });
            }
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let p = Rect::new(MARGIN, MARGIN, W, H);
        c.shadow(p, RADIUS, 8.0, 24.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 60.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        c.text(
            &utf16("Clipboard"),
            &self.st.title,
            Rect::new(p.x + PAD + 2.0, p.y + 14.0, 200.0, 34.0),
            TEXT,
        );
        let history = self.history.borrow();
        let cb = Self::clear_button();
        if !history.is_empty() {
            if self.hover == Some(Hit::ClearAll) {
                c.fill_round_rect(cb, 15.0, CARD_HOVER);
            }
            c.text(&utf16("Clear all"), &self.st.button, cb, MUTED);
        }
        // The search line.
        let s = Rect::new(p.x + PAD, p.y + 56.0, W - 2.0 * PAD, 36.0);
        c.fill_round_rect(s, 10.0, CARD);
        c.stroke_round_rect(s.inset(0.5, 0.5), 9.5, BORDER, 1.0);
        c.text(
            &utf16("\u{E721}"),
            &self.st.glyph,
            Rect::new(s.x + 6.0, s.y, 26.0, s.h),
            MUTED,
        );
        let tr = Rect::new(s.x + 34.0, s.y, s.w - 44.0, s.h);
        if self.query.is_empty() {
            c.text(&utf16("Type to search"), &self.st.search, tr, FAINT);
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.st.search, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.st.search).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, s.y + 10.0, 1.5, 16.0), ACCENT);
        }
        let items = history.view(&self.query);
        let area = Self::list_area();
        if items.is_empty() {
            let msg = if history.is_empty() {
                "Nothing copied yet.\nCopy text or a picture and it shows up here."
            } else {
                "Nothing matches."
            };
            c.text(
                &utf16(msg),
                &self.st.empty,
                Rect::new(area.x, area.y + 120.0, area.w, 60.0),
                FAINT,
            );
        }
        let now = self.now.unwrap_or_else(Instant::now);
        c.clip(area, |c| {
            for (i, (item, r)) in self.layout(&items).into_iter().enumerate() {
                if r.bottom() < area.y || r.y > area.bottom() {
                    continue;
                }
                self.draw_card(c, item, r, i == self.selected, now);
            }
        });
        let foot = Rect::new(p.x + PAD, p.bottom() - FOOT_H, W - 2.0 * PAD, FOOT_H - 6.0);
        c.text(
            &utf16("Enter pastes  ·  Del removes  ·  Esc closes"),
            &self.st.meta,
            foot,
            FAINT,
        );
    }

    fn draw_card(&self, c: &mut Canvas<'_>, item: &Item, r: Rect, selected: bool, now: Instant) {
        let hover = matches!(self.hover, Some(Hit::Card(id) | Hit::Pin(id) | Hit::Remove(id)) if id == item.id);
        c.fill_round_rect(r, 12.0, if hover { CARD_HOVER } else { CARD });
        if selected {
            c.stroke_round_rect(r.inset(1.0, 1.0), 11.0, ACCENT, 1.5);
        }
        let inner = r.inset(12.0, 10.0);
        let meta = match &item.content {
            Content::Text(t) => {
                c.text(
                    &utf16(&preview(t)),
                    &self.st.body,
                    Rect::new(inner.x, inner.y, inner.w - 60.0, inner.h - 16.0),
                    TEXT,
                );
                let n = t.chars().count();
                format!("Text · {n} characters · {}", ago(item.at, now))
            }
            Content::Image { width, height, .. } => {
                let box_r = Rect::new(inner.x, inner.y, inner.w - 60.0, inner.h - 18.0);
                match self.thumbs.get(&item.id) {
                    Some(Some(img)) => {
                        let (iw, ih) = img.size();
                        let s = (box_r.w / iw as f32).min(box_r.h / ih as f32).min(1.0);
                        let (w, h) = (iw as f32 * s, ih as f32 * s);
                        c.fill_round_rect_image_cover(img, Rect::new(box_r.x, box_r.y, w, h), 6.0);
                    }
                    _ => {
                        c.fill_round_rect(box_r, 6.0, Color::rgba(0, 0, 0, 0.25));
                        c.text(&utf16("\u{EB9F}"), &self.st.glyph, box_r, MUTED);
                    }
                }
                format!("Image · {width} × {height} · {}", ago(item.at, now))
            }
        };
        c.text(
            &utf16(&meta),
            &self.st.meta,
            Rect::new(inner.x, inner.bottom() - 14.0, inner.w, 16.0),
            FAINT,
        );
        // Pin (always shown when pinned) and remove (on hover and selection).
        let pr = Self::pin_rect(r);
        if item.pinned || hover || selected {
            if self.hover == Some(Hit::Pin(item.id)) {
                c.fill_round_rect(pr, 7.0, Color::rgba(255, 255, 255, 0.12));
            }
            let (g, col) = if item.pinned {
                ("\u{E840}", ACCENT)
            } else {
                ("\u{E718}", MUTED)
            };
            c.text(&utf16(g), &self.st.glyph, pr, col);
        }
        if hover || selected {
            let rr = Self::remove_rect(r);
            if self.hover == Some(Hit::Remove(item.id)) {
                c.fill_round_rect(rr, 7.0, Color::rgba(255, 255, 255, 0.12));
            }
            c.text(&utf16("\u{E711}"), &self.st.small_glyph, rr, MUTED);
        }
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    fn view_ids(&self) -> Vec<u64> {
        self.history
            .borrow()
            .view(&self.query)
            .iter()
            .map(|i| i.id)
            .collect()
    }

    /// Scrolls so the selected card is in the list.
    fn keep_selected_visible(&mut self) {
        let history = self.history.borrow();
        let items = history.view(&self.query);
        let area = Self::list_area();
        let mut y = 0.0;
        for (i, item) in items.iter().enumerate() {
            let h = Self::card_h(item);
            if i == self.selected {
                if y < self.scroll {
                    self.scroll = y;
                } else if y + h > self.scroll + area.h {
                    self.scroll = y + h - area.h;
                }
                break;
            }
            y += h + GAP;
        }
    }

    fn clamp_scroll(&mut self) {
        let history = self.history.borrow();
        let items = history.view(&self.query);
        let max = (Self::content_height(&items) - Self::list_area().h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
    }

    fn paste(&mut self, win: Win, id: u64) {
        self.hide(win);
        if let Some(to) = self.reply_to {
            to.post(PASTE, id as usize, 0);
        }
    }

    fn save_pins(&self) {
        let text = self.history.borrow().pins_text();
        if let Err(e) = save_pins(&text) {
            eprintln!("clipboard pins not saved: {e}");
        }
    }

    fn after_change(&mut self, win: Win) {
        let n = self.view_ids().len();
        self.selected = self.selected.min(n.saturating_sub(1));
        self.clamp_scroll();
        self.request_frame(win);
    }
}

/// Where pinned text is kept.
pub fn pins_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| {
        std::path::PathBuf::from(d)
            .join("CrowShell")
            .join("clipboard-pins.txt")
    })
}

fn save_pins(text: &str) -> std::io::Result<()> {
    let Some(p) = pins_path() else {
        return Ok(());
    };
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &p)
}

impl WindowHandler for Panel {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        match m.id {
            SHOW => {
                self.show(win);
                Some(0)
            }
            HIDE => {
                self.hide(win);
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                let ids = self.view_ids();
                if k == VK_ESCAPE.0 {
                    if self.query.is_empty() {
                        self.hide(win);
                    } else {
                        self.query.clear();
                        self.after_change(win);
                    }
                } else if k == VK_DOWN.0 && !ids.is_empty() {
                    self.selected = (self.selected + 1).min(ids.len() - 1);
                    self.keep_selected_visible();
                    self.request_frame(win);
                } else if k == VK_UP.0 {
                    self.selected = self.selected.saturating_sub(1);
                    self.keep_selected_visible();
                    self.request_frame(win);
                } else if k == VK_RETURN.0 {
                    if let Some(&id) = ids.get(self.selected) {
                        self.paste(win, id);
                    }
                } else if k == 0x2E {
                    if let Some(&id) = ids.get(self.selected) {
                        let pinned = self.history.borrow().get(id).is_some_and(|i| i.pinned);
                        self.history.borrow_mut().remove(id);
                        if pinned {
                            self.save_pins();
                        }
                        self.after_change(win);
                    }
                } else if k == VK_BACK.0 {
                    self.query.pop();
                    self.selected = 0;
                    self.scroll = 0.0;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_CHAR => {
                if let Some(c) =
                    char::from_u32(m.wparam as u32).filter(|&c| c >= ' ' && c != '\u{7f}')
                {
                    self.query.push(c);
                    self.selected = 0;
                    self.scroll = 0.0;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                self.scroll -= crow_win32::wheel::by(
                    m.wheel_delta() as f32 / 120.0,
                    60.0,
                    Self::list_area().h,
                );
                self.clamp_scroll();
                self.request_frame(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                match self.hit(x, y) {
                    Some(Hit::Card(id)) => self.paste(win, id),
                    Some(Hit::Pin(id)) => {
                        self.history.borrow_mut().toggle_pin(id);
                        self.save_pins();
                        self.after_change(win);
                    }
                    Some(Hit::Remove(id)) => {
                        let pinned = self.history.borrow().get(id).is_some_and(|i| i.pinned);
                        self.history.borrow_mut().remove(id);
                        if pinned {
                            self.save_pins();
                        }
                        self.after_change(win);
                    }
                    Some(Hit::ClearAll) => {
                        self.history.borrow_mut().clear();
                        self.after_change(win);
                    }
                    None => {
                        if !Rect::new(MARGIN, MARGIN, W, H).contains(x, y) {
                            self.hide(win);
                        }
                    }
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the panel with sample items, for design review.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    use crow_win32::clipboard::Clip;
    let history: Shared = Rc::new(RefCell::new(History::new()));
    {
        let mut h = history.borrow_mut();
        h.add(Clip::Text("git commit -m \"Clipboard history\"".into()));
        h.add(Clip::Text(
            "fn main() {\n    println!(\"hello from CrowShell\");\n}\nmore lines are cut".into(),
        ));
        // A small gradient picture.
        let (w, hh) = (320u32, 180u32);
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&(w as i32).to_le_bytes());
        dib.extend_from_slice(&(hh as i32).to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&[0u8; 24]);
        for y in 0..hh {
            for x in 0..w {
                dib.extend_from_slice(&[
                    (200 * x / w + 40) as u8,
                    (120 * y / hh + 60) as u8,
                    (90 + 100 * (w - x) / w) as u8,
                    0,
                ]);
            }
        }
        h.add(Clip::Dib(dib));
        h.add(Clip::Text(
            "https://learn.microsoft.com/windows/win32/dataxchg/clipboard".into(),
        ));
        let pinned = h.view("git")[0].id;
        h.toggle_pin(pinned);
    }
    let mut p = Panel::new(Default::default(), history)?;
    p.visible = true;
    p.selected = 1;
    p.ensure_thumbs();
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (w, h) = (
        dpi::to_px(W + 2.0 * MARGIN, d) as u32,
        dpi::to_px(H + 2.0 * MARGIN, d) as u32,
    );
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("clipboard snapshot {path}");
    Ok(())
}
