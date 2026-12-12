//! The notifications part of the Win+N panel: the cards above the calendar, those of an app
//! together, with the buttons the app gave them (`crow_win32::toast`). Reading Windows'
//! notifications happens on a worker ([`start`]); this holds what came back, and lays out and
//! draws it.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use crow_render::{Align, Canvas, Image, Pixels, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::notify::{self, Note};
use crow_win32::shell::Bgra;
use crow_win32::toast::{self, Does};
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
/// How high the card with them is at least, when there are any.
pub const LEAST: f32 = HEAD + MIN_LIST;
/// Above the cards of an app that has several.
const GROUP: f32 = 24.0;
/// A notification's own buttons, and its picture.
const BUTTON_H: f32 = 28.0;
const BUTTON_GAP: f32 = 6.0;
const PICTURE: f32 = 40.0;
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
    /// A button of a notification's own.
    Button(u32, usize),
    /// The notifications of the app that this one is of.
    ClearApp(u32),
    /// Windows' page where the user lets apps read notifications.
    Allow,
}

impl Hit {
    /// Which of a notification's own buttons it is.
    pub fn button(self) -> Option<usize> {
        match self {
            Hit::Button(_, b) => Some(b),
            _ => None,
        }
    }
}

/// What the worker does before it reads the list again.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ask {
    Read,
    Remove(Vec<u32>),
    Clear,
    /// Does what a click on a notification does, and removes it.
    Do {
        id: u32,
        app_id: String,
        what: Does,
    },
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
            Ask::Remove(ids) => ids.into_iter().try_for_each(notify::remove),
            Ask::Clear => notify::clear(),
            Ask::Do { id, app_id, what } => {
                do_it(app_id, &what);
                notify::remove(id)
            }
        };
        if let Err(e) = done {
            eprintln!("notifications: {e}");
        }
        let mut notes = notify::list().map_err(|e| e.message());
        if let Ok(Some(all)) = &mut notes {
            notify::attach(all);
        }
        notes
    };
    let wanted: HashSet<String> = notes
        .iter()
        .flatten()
        .flatten()
        .map(|n| n.app_id.clone())
        .filter(|id| !id.is_empty() && !known.contains(id))
        .collect();
    let mut found = pictures(notes.iter().flatten().flatten(), known);
    if !wanted.is_empty() {
        found.extend(icons(wanted.into_iter().collect()));
    }
    Found {
        notes,
        icons: found,
    }
}

/// What a click does; where it is not known how, the app opens.
fn do_it(app_id: String, what: &Does) {
    match toast::does(&app_id, what, &[]) {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => eprintln!("notification: {e}"),
    }
    // Programs are started from a single-threaded apartment.
    let open = std::thread::spawn(move || {
        let _com = crow_win32::com::init_sta();
        if let Err(e) = crow_win32::shell::open_app(&app_id) {
            crate::failed(&app_id, &e);
        }
    });
    let _ = open.join();
}

/// The notifications' own pictures (kept with the icons, by their path).
fn pictures<'a>(
    notes: impl Iterator<Item = &'a Note>,
    known: &HashSet<String>,
) -> Vec<(String, Option<Bgra>)> {
    let paths: HashSet<String> = notes
        .filter_map(|n| n.toast.as_ref()?.picture.as_ref())
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !known.contains(p))
        .collect();
    if paths.is_empty() {
        return Vec::new();
    }
    let px = (2.0 * PICTURE) as u32;
    let r = Renderer::new().ok();
    let decode = |p: &str| {
        let pixels = r.as_ref()?.decode_photo(p, (px, px), 0).ok()?.pixels;
        Some(Bgra {
            width: pixels.width,
            height: pixels.height,
            data: pixels.data,
        })
    };
    paths
        .into_iter()
        .map(|p| {
            let picture = decode(&p);
            (p, picture)
        })
        .collect()
}

/// The notifications of an app together, where its newest is.
fn grouped(notes: Vec<Note>) -> Vec<Note> {
    let mut groups: Vec<Vec<Note>> = Vec::new();
    for n in notes {
        let same = |g: &&mut Vec<Note>| g[0].app_id == n.app_id && g[0].app == n.app;
        match groups.iter_mut().find(same) {
            Some(g) => g.push(n),
            None => groups.push(vec![n]),
        }
    }
    groups.into_iter().flatten().collect()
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
    buttons: Vec<Vec<u16>>,
    /// Height of the body text, and of the whole card.
    body_h: f32,
    h: f32,
}

impl Item {
    /// What its picture is kept under.
    fn picture(&self) -> Option<std::borrow::Cow<'_, str>> {
        let t = self.note.toast.as_ref()?;
        Some(t.picture.as_ref()?.to_string_lossy())
    }
}

/// What there is in the list, from its top: the head of an app's cards (how many there are),
/// and the cards.
enum Row<'a> {
    Head(&'a Item, usize),
    Card(&'a Item),
}

impl Row<'_> {
    fn h(&self) -> f32 {
        match self {
            Row::Head(..) => GROUP,
            Row::Card(i) => i.h,
        }
    }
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
    /// The same of the messages that are not Windows'.
    seen_own: u64,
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
            seen_own: 0,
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
            Ok(Some(notes)) => grouped(notes),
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
        let toast = note.toast.as_ref();
        let picture = toast.is_some_and(|t| t.picture.is_some());
        let room = if picture { PICTURE + 10.0 } else { 0.0 };
        let text_w = w - 2.0 * (SIDE + INSET) - room;
        let buttons: Vec<Vec<u16>> = toast
            .map(|t| t.buttons.iter().map(|b| utf16(&b.text)).collect())
            .unwrap_or_default();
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
            h: 10.0
                + ICON
                + 6.0
                + (title_h + body_h).max(if picture { PICTURE } else { 0.0 })
                + if buttons.is_empty() {
                    0.0
                } else {
                    8.0 + BUTTON_H
                }
                + 10.0,
            body,
            body_h,
            buttons,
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
        let news = |i: &&Item| match i.note.id & OWN {
            0 => i.note.time > seen,
            _ => i.note.time > self.seen_own,
        };
        self.items.iter().filter(news).count()
    }

    /// The notifications of the same app as `id`, that one with them.
    pub fn same_app(&self, id: u32) -> Vec<u32> {
        let Some(of) = self.get(id) else {
            return Vec::new();
        };
        let key = |i: &Item| (i.note.id & OWN, i.note.app_id.clone(), i.app.clone());
        let all = self.items.iter().filter(|i| key(i) == key(of));
        all.map(|i| i.note.id).collect()
    }

    /// The messages that are not Windows'.
    pub fn own(&self) -> Vec<u32> {
        let all = self.items.iter().map(|i| i.note.id);
        all.filter(|id| id & OWN != 0).collect()
    }

    /// What a click on notification `id`, or on one of its buttons, does; `None`: its app
    /// does not say.
    pub fn does(&self, id: u32, button: Option<usize>) -> Option<(String, Does)> {
        let n = &self.get(id)?.note;
        let t = n.toast.as_ref()?;
        let what = match button {
            Some(b) => t.buttons.get(b)?.does.clone(),
            None => t.click.clone()?,
        };
        Some((n.app_id.clone(), what))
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
        Some(match self.get(id) {
            _ if Self::dismiss_button(card).contains(x, y) => Hit::Dismiss(id),
            Some(i) => Self::hit_card(i, card, x, y),
            None => Hit::Open(id),
        })
    }

    /// What is at a point of a card: one of its buttons, or itself.
    fn hit_card(i: &Item, card: Rect, x: f32, y: f32) -> Hit {
        let at = Self::buttons(i, card);
        match at.iter().position(|b| b.contains(x, y)) {
            Some(b) => Hit::Button(i.note.id, b),
            None => Hit::Open(i.note.id),
        }
    }

    /// Where a card's own buttons are.
    fn buttons(i: &Item, card: Rect) -> Vec<Rect> {
        let n = i.buttons.len();
        let all = card.w - 2.0 * INSET;
        let w = (all - (n.max(1) - 1) as f32 * BUTTON_GAP) / n.max(1) as f32;
        let y = card.bottom() - 10.0 - BUTTON_H;
        (0..n)
            .map(|k| {
                let x = card.x + INSET + k as f32 * (w + BUTTON_GAP);
                Rect::new(x, y, w, BUTTON_H)
            })
            .collect()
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
        let own = self.items.iter().filter(|i| i.note.id & OWN != 0);
        let newest = own.map(|i| i.note.time).max().unwrap_or(0);
        self.seen_own = self.seen_own.max(newest);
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

    fn rows(&self) -> Vec<Row<'_>> {
        let mut v = Vec::new();
        let mut rest = self.items.as_slice();
        while let Some(first) = rest.first() {
            let same = |i: &Item| i.note.app_id == first.note.app_id && i.app == first.app;
            let n = rest.iter().take_while(|i| same(i)).count();
            if n > 1 {
                v.push(Row::Head(first, n));
            }
            v.extend(rest[..n].iter().map(Row::Card));
            rest = &rest[n..];
        }
        v
    }

    fn content(&self) -> f32 {
        let rows = self.rows();
        let gaps = rows.len().saturating_sub(1) as f32 * GAP;
        rows.iter().map(Row::h).sum::<f32>() + gaps
    }

    /// Height of the whole card, at most `max` (where there is room for a few).
    pub fn height(&self, max: f32) -> f32 {
        if self.items.is_empty() {
            return HEAD + 40.0;
        }
        (HEAD + self.content() + FOOT).min(max.max(LEAST))
    }

    fn list_area(p: Rect) -> Rect {
        Rect::new(p.x, p.y + HEAD, p.w, (p.h - HEAD - FOOT).max(0.0))
    }

    /// Scrolls by wheel notches (0: only keeps the list in range after it changed).
    pub fn wheel(&mut self, notches: f32, p: Rect) {
        let page = Self::list_area(p).h;
        let over = (self.content() - page).max(0.0);
        self.scroll = (self.scroll - crow_win32::wheel::by(notches, 60.0, page)).clamp(0.0, over);
    }

    /// The rows that show, and where.
    fn placed(&self, p: Rect) -> Vec<(Row<'_>, Rect)> {
        let a = Self::list_area(p);
        let mut y = a.y - self.scroll;
        let mut v = Vec::new();
        for i in self.rows() {
            let r = Rect::new(a.x + SIDE, y, a.w - 2.0 * SIDE, i.h());
            y += r.h + GAP;
            if r.bottom() > a.y && r.y < a.bottom() {
                v.push((i, r));
            }
        }
        v
    }

    /// The button that removes an app's notifications, in the head above them.
    fn clear_app_button(head: Rect) -> Rect {
        Rect::new(head.right() - 60.0, head.y, 60.0, head.h)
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
        let (row, r) = self.placed(p).into_iter().find(|(_, r)| r.contains(x, y))?;
        match row {
            Row::Head(i, _) => Self::clear_app_button(r)
                .contains(x, y)
                .then_some(Hit::ClearApp(i.note.id)),
            Row::Card(i) if Self::dismiss_button(r).contains(x, y) => Some(Hit::Dismiss(i.note.id)),
            Row::Card(i) => Some(Self::hit_card(i, r, x, y)),
        }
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
            for (row, r) in self.placed(p) {
                match row {
                    Row::Head(i, n) => self.draw_head(c, i, n, r),
                    Row::Card(i) => self.draw_card(c, i, r, now),
                }
            }
        });
    }

    /// Above the cards of an app that has several: its name, and what removes them.
    fn draw_head(&self, c: &mut Canvas<'_>, i: &Item, n: usize, r: Rect) {
        let mut name = i.app.clone();
        name.extend(utf16(&format!("  \u{00B7}  {n}")));
        let at = Rect::new(r.x + 4.0, r.y, r.w - 70.0, r.h);
        c.text(&name, &self.app, at, MUTED);
        let b = Self::clear_app_button(r);
        let hover = self.hover == Some(Hit::ClearApp(i.note.id));
        if hover {
            c.fill_round_rect(b, 7.0, CARD_HOVER);
        }
        c.text(
            &utf16("Clear"),
            &self.link,
            b,
            if hover { TEXT } else { MUTED },
        );
    }

    fn draw_card(&self, c: &mut Canvas<'_>, i: &Item, r: Rect, now: u64) {
        let id = i.note.id;
        let over = matches!(
            self.hover,
            Some(Hit::Open(h) | Hit::Dismiss(h) | Hit::Button(h, _)) if h == id
        );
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
        let picture = i
            .picture()
            .and_then(|p| self.icons.get(p.as_ref())?.as_ref());
        if let Some(img) = picture {
            let at = Rect::new(r.right() - INSET - PICTURE, y, PICTURE, PICTURE);
            c.fill_round_rect_image_cover(img, at, 8.0);
        }
        // Room is kept for it also where it could not be read.
        let w = match i.picture() {
            Some(_) => w - PICTURE - 10.0,
            None => w,
        };
        if !i.title.is_empty() {
            let at = Rect::new(x, y, w, LINE);
            c.text(&i.title, &self.title, at, TEXT);
            y += LINE + 2.0;
        }
        if i.body_h > 0.0 {
            let at = Rect::new(x, y, w, i.body_h);
            c.text(&i.body, &self.body, at, TEXT.with_alpha(0.8));
        }
        for (k, (b, text)) in Self::buttons(i, r).into_iter().zip(&i.buttons).enumerate() {
            let hover = self.hover == Some(Hit::Button(id, k));
            c.fill_round_rect(b, 8.0, if hover { CARD_PRESSED } else { CARD_HOVER });
            c.text(text, &self.link, b.inset(6.0, 0.0), TEXT);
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
            toast: (id == 3).then(|| toast::Toast {
                buttons: ["Reply to all", "Archive"]
                    .map(|text| toast::Button {
                        text: text.into(),
                        does: Does::Goes,
                        input: None,
                    })
                    .to_vec(),
                picture: Some(r"C:\Windows\Web\Wallpaper\Windows\img0.jpg".into()),
                ..Default::default()
            }),
        };
        let long = "Tomorrow at 10:30 in the Main Street practice, second floor. Please bring \
                    the form you were sent and arrive ten minutes early so there is time to \
                    read it together with the assistant.";
        let notes = vec![
            note(3, "Mail", "Crow Weekly", "Three new nests near the mill", 0),
            note(2, "Calendar", "Dentist", long, 12),
            note(4, "Mail", "Anna", "See you at noon?", 30),
            note(1, "Store", "Updates installed", "", 5000),
        ];
        let icons = pictures(notes.iter(), &HashSet::new());
        let found = Found {
            notes: Ok(Some(notes)),
            icons,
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
            toast: None,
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
            toast: None,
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
        // The head of the three, then they.
        let clear = p.right() - SIDE - 20.0;
        assert_eq!(n.hit(p, clear, 20.0 + HEAD + 5.0), Some(Hit::ClearApp(30)));
        assert_eq!(n.hit(p, 60.0, 20.0 + HEAD + 5.0), None);
        assert_eq!(n.same_app(20), [30, 20, 10]);
        let first = 20.0 + HEAD + GROUP + GAP;
        assert_eq!(n.hit(p, 60.0, first + 5.0), Some(Hit::Open(30)));
        let last = p.bottom() - FOOT - 5.0;
        assert_eq!(n.hit(p, 60.0, last), Some(Hit::Open(10)));
        assert_eq!(n.hit(p, 60.0, 25.0), None);
        assert_eq!(n.hit(p, p.right() - 40.0, 40.0), Some(Hit::Clear));
        let x = p.right() - SIDE - 20.0;
        assert_eq!(n.hit(p, x, first + 15.0), Some(Hit::Dismiss(30)));
    }

    #[test]
    fn those_of_an_app_are_together_where_the_newest_is() {
        let note = |id: u32, app: &str| Note {
            id,
            app: app.into(),
            app_id: app.into(),
            title: String::new(),
            body: String::new(),
            time: u64::from(id),
            toast: None,
        };
        let v = grouped(vec![note(9, "b"), note(8, "a"), note(7, "b"), note(6, "c")]);
        let ids: Vec<u32> = v.iter().map(|n| n.id).collect();
        assert_eq!(ids, [9, 7, 8, 6]);
    }

    #[test]
    fn a_notification_has_its_own_buttons() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.demo(&r, 330.0);
        let card = Rect::new(0.0, 0.0, 310.0, n.card_height(3).unwrap());
        let y = card.bottom() - 15.0;
        assert_eq!(n.hit_one(3, card, 40.0, y), Some(Hit::Button(3, 0)));
        assert_eq!(n.hit_one(3, card, 250.0, y), Some(Hit::Button(3, 1)));
        assert_eq!(n.hit_one(3, card, 40.0, 40.0), Some(Hit::Open(3)));
        assert_eq!(n.does(3, Some(1)).map(|d| d.1), Some(Does::Goes));
        assert!(n.does(3, None).is_none() && n.does(2, None).is_none());
    }

    #[test]
    fn says_when_in_short() {
        let n = now();
        assert_eq!(when(n, n), utf16("now"));
        assert_eq!(when(n - 5 * MINUTE, n), utf16("5 min"));
        assert!(!when(n - 3 * 24 * 60 * MINUTE, n).is_empty());
    }
}
