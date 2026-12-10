//! The notifications part of the Win+N panel: the cards above the calendar. Reading Windows'
//! notifications happens on a worker ([`start`]); this holds what came back, and lays out and
//! draws it.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use crow_render::{Align, Canvas, Image, Pixels, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::notify::{self, Note};
use crow_win32::shell::Bgra;
use crow_win32::{Win, clock};

use crate::app_list;

const HEAD: f32 = 48.0;
const FOOT: f32 = 10.0;
const GAP: f32 = 6.0;
const SIDE: f32 = 10.0;
const INSET: f32 = 12.0;
const ICON: f32 = 18.0;
/// Title and body lines.
const LINE: f32 = 17.0;
const BODY_LINES: f32 = 3.0;
/// The list gets at least this much room when there is more in it.
const MIN_LIST: f32 = 110.0;
/// Icons are read at this size (sharp up to 200 %).
const ICON_PX: u32 = 48;
const MINUTE: u64 = 600_000_000; // file time units
/// In the id of a message that is not Windows' (those are counted from 1).
pub const OWN: u32 = 0x8000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Clear,
    Open(u32),
    Dismiss(u32),
    /// Windows' page where the user lets apps read notifications.
    Allow,
}

/// What the worker does before it reads the list again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    Read,
    Remove(u32),
    Clear,
}

/// What the worker found.
pub struct Found {
    notes: Result<Option<Vec<Note>>, String>,
    icons: Vec<(String, Option<Bgra>)>,
}

/// Runs `ask` on a worker and reads the notifications (with the icons of apps not in
/// `known`); `msg` is posted to `win` when the result is in `tx`'s channel.
pub fn start(ask: Ask, known: HashSet<String>, tx: Sender<Found>, win: Win, msg: u32) -> bool {
    std::thread::Builder::new()
        .name("notifications".into())
        .spawn(move || {
            let found = find(ask, &known);
            if tx.send(found).is_ok() {
                win.post(msg, 0, 0);
            }
        })
        .is_ok()
}

fn find(ask: Ask, known: &HashSet<String>) -> Found {
    let notes = {
        let _com = crow_win32::com::init_mta();
        let done = match ask {
            Ask::Read => Ok(()),
            Ask::Remove(id) => notify::remove(id),
            Ask::Clear => notify::clear(),
        };
        if let Err(e) = done {
            eprintln!("notifications: {e}");
        }
        notify::list().map_err(|e| e.message())
    };
    let wanted: HashSet<String> = notes
        .iter()
        .flatten()
        .flatten()
        .map(|n| n.app_id.clone())
        .filter(|id| !id.is_empty() && !known.contains(id))
        .collect();
    if wanted.is_empty() {
        return Found {
            notes,
            icons: Vec::new(),
        };
    }
    Found {
        notes,
        icons: icons(wanted.into_iter().collect()),
    }
}

/// The icons of apps, read in a helper process, or here when it cannot run.
fn icons(wanted: Vec<String>) -> Vec<(String, Option<Bgra>)> {
    match app_list::icons(ICON_PX, &wanted) {
        Ok(mut found) => wanted
            .into_iter()
            .map(|id| {
                let at = found.iter().position(|(i, _)| *i == id);
                let icon = at.map(|at| found.swap_remove(at).1);
                (id, icon)
            })
            .collect(),
        Err(e) => {
            eprintln!("app icons: {e}; reading them in this process");
            // The shell's icons want a single-threaded apartment: a thread of their own.
            let icons = std::thread::spawn(move || {
                let _com = crow_win32::com::init_sta();
                wanted
                    .into_iter()
                    .map(|id| {
                        let icon = app_list::icon(ICON_PX, &id);
                        (id, icon)
                    })
                    .collect()
            });
            icons.join().unwrap_or_default()
        }
    }
}

struct Item {
    note: Note,
    title: Vec<u16>,
    body: Vec<u16>,
    app: Vec<u16>,
    /// Height of the body text, and of the whole card.
    body_h: f32,
    h: f32,
}

enum State {
    /// Not read yet.
    Unknown,
    /// Windows does not let apps read them.
    NotAllowed,
    Failed(String),
    Read,
}

pub struct Notes {
    state: State,
    items: Vec<Item>,
    icons: HashMap<String, Option<Image>>,
    scroll: f32,
    pub hover: Option<Hit>,
    /// The newest notification the user has seen here, as a file time; `None` before the
    /// first reading.
    seen: Option<u64>,
    head: TextStyle,
    app: TextStyle,
    time: TextStyle,
    title: TextStyle,
    body: TextStyle,
    link: TextStyle,
    empty: TextStyle,
    glyph: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Now, as a file time.
pub fn now() -> u64 {
    const UNIX: u64 = 116_444_736_000_000_000;
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    UNIX + d.as_nanos() as u64 / 100
}

/// "now", "5 min", the time (today), or the day.
fn when(time: u64, now: u64) -> Vec<u16> {
    match now.saturating_sub(time) / MINUTE {
        0 => utf16("now"),
        m @ 1..60 => utf16(&format!("{m} min")),
        _ => {
            let (Some(t), Some(today)) = (clock::from_file_time(time), clock::from_file_time(now))
            else {
                return Vec::new();
            };
            if (t.year(), t.month(), t.day()) == (today.year(), today.month(), today.day()) {
                t.time_short()
            } else {
                t.month_day()
            }
        }
    }
}

impl Notes {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            state: State::Unknown,
            items: Vec::new(),
            icons: HashMap::new(),
            scroll: 0.0,
            hover: None,
            seen: None,
            head: r.text_style(FONT, 13.5, S, Align::Leading)?,
            app: r.text_style(FONT, 11.0, N, Align::Leading)?,
            time: r.text_style(FONT, 11.0, N, Align::Trailing)?,
            title: r.text_style(FONT, 12.5, S, Align::Leading)?,
            body: r.text_style(FONT, 12.0, N, Align::Leading)?.wrapped()?,
            link: r.text_style(FONT, 11.5, S, Align::Center)?,
            empty: r.text_style(FONT, 12.0, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
        })
    }

    /// Apps whose icons are here already.
    pub fn known_icons(&self) -> HashSet<String> {
        self.icons.keys().cloned().collect()
    }

    /// Takes a worker's result, for a card `w` wide. Returns whether the list changed.
    pub fn take(&mut self, f: Found, r: &Renderer, w: f32) -> bool {
        for (id, b) in f.icons {
            let img = b.and_then(|b| {
                let p = Pixels {
                    width: b.width,
                    height: b.height,
                    data: b.data,
                };
                r.image_from_pixels(&p, 96.0).ok()
            });
            self.icons.insert(id, img);
        }
        let notes = match f.notes {
            Ok(Some(notes)) => notes,
            Ok(None) => {
                let news = !matches!(self.state, State::NotAllowed);
                self.state = State::NotAllowed;
                self.items.retain(|i| i.note.id & OWN != 0);
                return news;
            }
            Err(e) => {
                let news = !matches!(&self.state, State::Failed(old) if *old == e);
                self.state = State::Failed(e);
                self.items.retain(|i| i.note.id & OWN != 0);
                return news;
            }
        };
        let same =
            matches!(self.state, State::Read) && notes.iter().eq(self.theirs().map(|i| &i.note));
        if same {
            return false;
        }
        self.state = State::Read;
        // What was there before CrowShell started is not news.
        if self.seen.is_none() {
            self.seen = Some(notes.first().map_or(0, |n| n.time));
        }
        self.items.retain(|i| i.note.id & OWN != 0);
        let theirs: Vec<Item> = notes.into_iter().map(|n| self.item(n, r, w)).collect();
        self.items.extend(theirs);
        true
    }

    fn item(&self, note: Note, r: &Renderer, w: f32) -> Item {
        let text_w = w - 2.0 * (SIDE + INSET);
        let body = utf16(&note.body);
        let body_h = if body.is_empty() {
            0.0
        } else {
            let full = r.measure_height(&body, &self.body, text_w);
            full.min(BODY_LINES * LINE).ceil()
        };
        let title_h = if note.title.is_empty() {
            0.0
        } else {
            LINE + 2.0
        };
        let app = if note.app.is_empty() {
            "Windows"
        } else {
            &note.app
        };
        Item {
            title: utf16(&note.title),
            app: utf16(app),
            body,
            body_h,
            h: 10.0 + ICON + 6.0 + title_h + body_h + 10.0,
            note,
        }
    }

    /// Adds a message that is not one of Windows' notifications (its id has [`OWN`]), until
    /// it is removed. `note.app_id` is only the name its icon is kept under.
    pub fn add(&mut self, note: Note, icon: Option<Image>, r: &Renderer, w: f32) {
        self.icons.insert(note.app_id.clone(), icon);
        self.remove(note.id);
        let item = self.item(note, r, w);
        self.items.insert(0, item);
    }

    /// Removes a message that was added.
    pub fn remove(&mut self, id: u32) {
        self.items.retain(|i| i.note.id != id);
    }

    /// Windows' notifications.
    fn theirs(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.note.id & OWN == 0)
    }

    /// How many arrived since the user last looked.
    pub fn unread(&self) -> usize {
        let seen = self.seen.unwrap_or(u64::MAX);
        self.items.iter().filter(|i| i.note.time > seen).count()
    }

    /// The newest one that arrived since the user last looked.
    pub fn newest_unread(&self) -> Option<u32> {
        let seen = self.seen?;
        let i = self.theirs().next()?;
        (i.note.time > seen).then_some(i.note.id)
    }

    fn get(&self, id: u32) -> Option<&Item> {
        self.items.iter().find(|i| i.note.id == id)
    }

    pub fn has(&self, id: u32) -> bool {
        self.get(id).is_some()
    }

    pub fn card_height(&self, id: u32) -> Option<f32> {
        Some(self.get(id)?.h)
    }

    /// What is at a point of notification `id`'s card, drawn at `card`.
    pub fn hit_one(&self, id: u32, card: Rect, x: f32, y: f32) -> Option<Hit> {
        if !card.contains(x, y) {
            return None;
        }
        Some(if Self::dismiss_button(card).contains(x, y) {
            Hit::Dismiss(id)
        } else {
            Hit::Open(id)
        })
    }

    pub fn draw_one(&self, c: &mut Canvas<'_>, id: u32, card: Rect) {
        if let Some(i) = self.get(id) {
            self.draw_card(c, i, card, now());
        }
    }

    /// The user is looking at them now.
    pub fn mark_seen(&mut self) {
        let newest = self.theirs().next().map(|i| i.note.time);
        if newest.is_some() {
            self.seen = self.seen.max(newest);
        }
    }

    pub fn scroll_to_top(&mut self) {
        self.scroll = 0.0;
        self.hover = None;
    }

    /// The app that sent notification `id`.
    pub fn app_id(&self, id: u32) -> Option<&str> {
        self.items
            .iter()
            .find(|i| i.note.id == id)
            .map(|i| i.note.app_id.as_str())
            .filter(|a| !a.is_empty())
    }

    fn content(&self) -> f32 {
        let gaps = self.items.len().saturating_sub(1) as f32 * GAP;
        self.items.iter().map(|i| i.h).sum::<f32>() + gaps
    }

    /// Height of the whole card, at most `max` (where there is room for a few).
    pub fn height(&self, max: f32) -> f32 {
        if self.items.is_empty() {
            return HEAD + 40.0;
        }
        (HEAD + self.content() + FOOT).min(max.max(HEAD + MIN_LIST))
    }

    fn list_area(p: Rect) -> Rect {
        Rect::new(p.x, p.y + HEAD, p.w, (p.h - HEAD - FOOT).max(0.0))
    }

    /// Scrolls by wheel notches (0: only keeps the list in range after it changed).
    pub fn wheel(&mut self, notches: f32, p: Rect) {
        let over = (self.content() - Self::list_area(p).h).max(0.0);
        self.scroll = (self.scroll - notches * 60.0).clamp(0.0, over);
    }

    /// The cards that show, and where.
    fn cards(&self, p: Rect) -> Vec<(&Item, Rect)> {
        let a = Self::list_area(p);
        let mut y = a.y - self.scroll;
        let mut v = Vec::new();
        for i in &self.items {
            let r = Rect::new(a.x + SIDE, y, a.w - 2.0 * SIDE, i.h);
            y += i.h + GAP;
            if r.bottom() > a.y && r.y < a.bottom() {
                v.push((i, r));
            }
        }
        v
    }

    fn clear_button(p: Rect) -> Rect {
        Rect::new(p.right() - 12.0 - 70.0, p.y + 11.0, 70.0, 26.0)
    }

    fn dismiss_button(card: Rect) -> Rect {
        Rect::new(card.right() - 32.0, card.y + 6.0, 26.0, 26.0)
    }

    pub fn hit(&self, p: Rect, x: f32, y: f32) -> Option<Hit> {
        if !self.items.is_empty() && Self::clear_button(p).contains(x, y) {
            return Some(Hit::Clear);
        }
        if !Self::list_area(p).contains(x, y) {
            return None;
        }
        if matches!(self.state, State::NotAllowed) {
            return Some(Hit::Allow);
        }
        let (i, r) = self.cards(p).into_iter().find(|(_, r)| r.contains(x, y))?;
        Some(if Self::dismiss_button(r).contains(x, y) {
            Hit::Dismiss(i.note.id)
        } else {
            Hit::Open(i.note.id)
        })
    }

    pub fn draw(&self, c: &mut Canvas<'_>, p: Rect) {
        let head = Rect::new(p.x + 16.0, p.y + 11.0, p.w - 110.0, 26.0);
        c.text(&utf16("Notifications"), &self.head, head, TEXT);
        if self.items.is_empty() {
            let text = match &self.state {
                State::Unknown => "",
                State::NotAllowed => "Let apps read notifications\u{2026}",
                State::Failed(e) => e,
                State::Read => "Nothing new",
            };
            let r = Rect::new(p.x + 16.0, p.y + HEAD - 8.0, p.w - 32.0, 34.0);
            let hover = self.hover == Some(Hit::Allow);
            c.text(
                &utf16(text),
                &self.empty,
                r,
                if hover { TEXT } else { MUTED },
            );
            return;
        }
        let b = Self::clear_button(p);
        let hover = self.hover == Some(Hit::Clear);
        c.fill_round_rect(b, 8.0, if hover { CARD_HOVER } else { CARD });
        c.text(&utf16("Clear all"), &self.link, b, TEXT);
        let now = now();
        c.clip(Self::list_area(p), |c| {
            for (i, r) in self.cards(p) {
                self.draw_card(c, i, r, now);
            }
        });
    }

    fn draw_card(&self, c: &mut Canvas<'_>, i: &Item, r: Rect, now: u64) {
        let id = i.note.id;
        let over = matches!(self.hover, Some(Hit::Open(h) | Hit::Dismiss(h)) if h == id);
        c.fill_round_rect(r, 10.0, if over { CARD_HOVER } else { CARD });
        let x = r.x + INSET;
        let w = r.w - 2.0 * INSET;
        let mut y = r.y + 10.0;
        let icon = Rect::new(x, y, ICON, ICON);
        match self.icons.get(&i.note.app_id) {
            Some(Some(img)) => c.photo(img, icon, 1.0, false),
            _ => {
                c.fill_round_rect(icon, 5.0, ACCENT);
                c.text(&utf16("\u{EA8F}"), &self.glyph, icon, TEXT); // a bell
            }
        }
        let row = Rect::new(x + ICON + 8.0, y, w - ICON - 8.0 - 70.0, ICON);
        c.text(&i.app, &self.app, row, MUTED);
        if over {
            let b = Self::dismiss_button(r);
            if self.hover == Some(Hit::Dismiss(id)) {
                c.fill_round_rect(b, 7.0, CARD_HOVER);
            }
            c.text(&utf16("\u{E8BB}"), &self.glyph, b, TEXT);
        } else {
            let at = Rect::new(r.right() - INSET - 70.0, y, 70.0, ICON);
            c.text(&when(i.note.time, now), &self.time, at, FAINT);
        }
        y += ICON + 6.0;
        if !i.title.is_empty() {
            let at = Rect::new(x, y, w, LINE);
            c.text(&i.title, &self.title, at, TEXT);
            y += LINE + 2.0;
        }
        if i.body_h > 0.0 {
            let at = Rect::new(x, y, w, i.body_h);
            c.text(&i.body, &self.body, at, TEXT.with_alpha(0.8));
        }
    }

    /// Made-up notifications, for design review.
    pub fn demo(&mut self, r: &Renderer, w: f32) {
        let n = now();
        let note = |id: u32, app: &str, title: &str, body: &str, minutes: u64| Note {
            id,
            app: app.into(),
            app_id: String::new(),
            title: title.into(),
            body: body.into(),
            time: n - minutes * MINUTE,
        };
        let long = "Tomorrow at 10:30 in the Main Street practice, second floor. Please bring \
                    the form you were sent and arrive ten minutes early so there is time to \
                    read it together with the assistant.";
        let notes = vec![
            note(3, "Mail", "Crow Weekly", "Three new nests near the mill", 0),
            note(2, "Calendar", "Dentist", long, 12),
            note(1, "Store", "Updates installed", "", 5000),
        ];
        let found = Found {
            notes: Ok(Some(notes)),
            icons: Vec::new(),
        };
        self.take(found, r, w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(times: &[u64]) -> Found {
        let notes = times.iter().map(|&t| Note {
            id: t as u32,
            app: "App".into(),
            app_id: String::new(),
            title: "Title".into(),
            body: "Body".into(),
            time: t,
        });
        Found {
            notes: Ok(Some(notes.collect())),
            icons: Vec::new(),
        }
    }

    #[test]
    fn only_news_counts_as_unread() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        assert!(n.take(found(&[20, 10]), &r, 330.0));
        assert_eq!(n.unread(), 0); // there before CrowShell
        assert!(!n.take(found(&[20, 10]), &r, 330.0)); // nothing changed
        assert!(n.take(found(&[30, 20, 10]), &r, 330.0));
        assert_eq!(n.unread(), 1);
        n.mark_seen();
        assert_eq!(n.unread(), 0);
        assert!(n.take(found(&[]), &r, 330.0));
        n.mark_seen(); // nothing to see: what was seen stays seen
        assert!(n.take(found(&[40, 30]), &r, 330.0));
        assert_eq!(n.unread(), 1);
    }

    #[test]
    fn messages_of_our_own_stay_beside_windows() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.take(found(&[20]), &r, 330.0);
        let own = Note {
            id: OWN | 7,
            app: "qBittorrent".into(),
            app_id: "tray icon 7".into(),
            title: "Done".into(),
            body: String::new(),
            time: 100,
        };
        n.add(own, None, &r, 330.0);
        assert!(!n.take(found(&[20]), &r, 330.0)); // nothing changed at Windows'
        assert!(n.take(found(&[50, 20]), &r, 330.0));
        assert!(n.has(OWN | 7));
        assert_eq!(n.newest_unread(), Some(50));
        n.mark_seen();
        n.take(found(&[60, 50, 20]), &r, 330.0);
        assert_eq!(n.newest_unread(), Some(60)); // also after a later one of our own
        n.remove(OWN | 7);
        assert!(!n.has(OWN | 7) && n.has(60));
    }

    #[test]
    fn finds_the_card_under_the_pointer() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.take(found(&[30, 20, 10]), &r, 330.0);
        let p = Rect::new(20.0, 20.0, 330.0, n.height(1000.0));
        assert_eq!(n.hit(p, 60.0, 20.0 + HEAD + 5.0), Some(Hit::Open(30)));
        let last = p.bottom() - FOOT - 5.0;
        assert_eq!(n.hit(p, 60.0, last), Some(Hit::Open(10)));
        assert_eq!(n.hit(p, 60.0, 25.0), None);
        assert_eq!(n.hit(p, p.right() - 40.0, 40.0), Some(Hit::Clear));
        let x = p.right() - SIDE - 20.0;
        let y = p.y + HEAD + 15.0;
        assert_eq!(n.hit(p, x, y), Some(Hit::Dismiss(30)));
    }

    #[test]
    fn says_when_in_short() {
        let n = now();
        assert_eq!(when(n, n), utf16("now"));
        assert_eq!(when(n - 5 * MINUTE, n), utf16("5 min"));
        assert!(!when(n - 3 * 24 * 60 * MINUTE, n).is_empty());
    }
}
