//! The notifications part of the Win+N panel: the cards above the calendar, those of an app
//! together, with the buttons the app gave them (`crow_win32::toast`), and its boxes to answer
//! in and choices. Reading Windows' notifications, and telling apps of a click, happens on a
//! worker ([`start`]): an app may not answer. This holds what came back, what was typed and
//! chosen, and lays out and draws it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crow_render::{Align, Canvas, Color, Image, Pixels, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_ui::field::{Field, Typed};
use crow_ui::kit::{Cx, Ui};
use crow_win32::notify::{self, Note};
use crow_win32::shell::Bgra;
use crow_win32::toast::{self, Does, Input, Kind};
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
/// A box to answer in, or a choice, and the button beside it.
const INPUT_H: f32 = 30.0;
const BESIDE_W: f32 = 72.0;
/// The line that says what became of a click.
const SAID_H: f32 = 18.0;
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
    /// One of its boxes to answer in, or choices.
    Input(u32, usize),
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

/// What a click on a notification, or a button of its own, does.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Act {
    pub id: u32,
    pub app_id: String,
    pub what: Does,
    /// What is in its boxes and choices, by their ids.
    pub inputs: Vec<(String, String)>,
    /// The click was on the notification itself: where its app can't be told, it opens.
    pub opens: bool,
}

/// What the worker does before it reads the list again.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ask {
    Read,
    Remove(Vec<u32>),
    Clear,
    /// Does what a click does, and removes the notification when that went well.
    Do(Act),
}

/// What the worker found.
pub struct Found {
    notes: Result<Option<Vec<Note>>, String>,
    icons: Vec<(String, Option<Bgra>)>,
    /// What became of an [`Ask::Do`].
    done: Option<(u32, Result<(), String>)>,
}

/// How long an app is given to answer a click on its notification. Its activator may hang
/// (a program that is stuck, a server that never answers): then the card says so, and its
/// buttons can be clicked again; the worker that waits for it is left to itself.
pub const TELL_LIMIT: Duration = Duration::from_secs(15);

/// What a card says of a click on it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Said {
    /// The app is being told, since then.
    Busy(Instant),
    Failed(String),
    /// Put off until then.
    Later(Vec<u16>),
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
    let mut did = None;
    let notes = {
        let _com = crow_win32::com::init_mta();
        let done = match ask {
            Ask::Read => Ok(()),
            Ask::Remove(ids) => ids.into_iter().try_for_each(notify::remove),
            Ask::Clear => notify::clear(),
            Ask::Do(act) => {
                let r = do_it(&act);
                let gone = match r {
                    Ok(()) => notify::remove(act.id),
                    Err(_) => Ok(()),
                };
                did = Some((act.id, r));
                gone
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
        done: did,
    }
}

/// What a click does. Where it is not known how, or it failed, a click on the notification
/// opens its app; a button says why it did nothing.
fn do_it(act: &Act) -> Result<(), String> {
    match toast::does(&act.app_id, &act.what, &act.inputs) {
        Ok(true) => return Ok(()),
        Ok(false) if !act.opens => return Err("it can't be told of this here".into()),
        Ok(false) => {}
        Err(e) if !act.opens => return Err(e.message()),
        Err(e) => eprintln!("notification: {e}"),
    }
    // Programs are started from a single-threaded apartment.
    let app_id = act.app_id.clone();
    let open = std::thread::spawn(move || {
        let _com = crow_win32::com::init_sta();
        if let Err(e) = crow_win32::shell::open_app(&app_id) {
            crate::failed(&app_id, &e);
        }
    });
    let _ = open.join();
    Ok(())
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
    /// The button beside each input, and those in the row below them.
    beside: Vec<Option<usize>>,
    row: Vec<usize>,
    said: Option<(Vec<u16>, Color)>,
    /// Height of the body text, and of the whole card.
    body_h: f32,
    h: f32,
}

/// Where the parts of a card below its text are.
struct Parts {
    /// Each input, and the button beside it.
    inputs: Vec<(Rect, Option<(usize, Rect)>)>,
    row: Vec<(usize, Rect)>,
    said: Option<Rect>,
}

impl Item {
    fn inputs(&self) -> &[Input] {
        self.note.toast.as_ref().map_or(&[], |t| &t.inputs)
    }

    /// What is below its text, from the card's bottom up: the row of buttons, the inputs, and
    /// what was said of a click.
    fn parts(&self, card: Rect) -> Parts {
        let (x, w) = (card.x + INSET, card.w - 2.0 * INSET);
        let mut y = card.bottom() - 10.0;
        let n = self.row.len();
        let bw = (w - (n.max(1) - 1) as f32 * BUTTON_GAP) / n.max(1) as f32;
        let mut row = Vec::new();
        if n > 0 {
            y -= BUTTON_H;
            for (k, b) in self.row.iter().enumerate() {
                let at = Rect::new(x + k as f32 * (bw + BUTTON_GAP), y, bw, BUTTON_H);
                row.push((*b, at));
            }
            y -= 8.0;
        }
        let mut inputs = Vec::new();
        for beside in self.beside.iter().rev() {
            y -= INPUT_H;
            let b = beside.map(|b| (b, Rect::new(x + w - BESIDE_W, y, BESIDE_W, INPUT_H)));
            let bw = if b.is_some() {
                BESIDE_W + BUTTON_GAP
            } else {
                0.0
            };
            inputs.push((Rect::new(x, y, w - bw, INPUT_H), b));
            y -= 8.0;
        }
        inputs.reverse();
        let said = self
            .said
            .as_ref()
            .map(|_| Rect::new(x, y - SAID_H, w, SAID_H));
        Parts { inputs, row, said }
    }

    /// How high its parts below the text are.
    fn parts_h(&self) -> f32 {
        let row = if self.row.is_empty() {
            0.0
        } else {
            8.0 + BUTTON_H
        };
        let said = if self.said.is_some() {
            4.0 + SAID_H
        } else {
            0.0
        };
        row + self.beside.len() as f32 * (8.0 + INPUT_H) + said
    }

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
    /// Where Tab is in the notification center: its card shows its ✕, as under the mouse.
    pub keyed: Option<Hit>,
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
    said_style: TextStyle,
    /// The text boxes' looks.
    kit: crow_ui::kit::Styles,
    /// What is typed in notifications' boxes, by notification and input (drawing keeps
    /// where the caret is).
    fields: RefCell<HashMap<(u32, usize), Field>>,
    /// The box typed in.
    focus: Option<(u32, usize)>,
    /// The choice made in an input, by its number.
    chosen: HashMap<(u32, usize), usize>,
    /// What a card says of a click on it.
    said: HashMap<u32, Said>,
    /// A notification whose app could not be told, since this was last asked.
    failed: Option<u32>,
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

/// The time it will be in `minutes`, as the clock shows it.
pub fn later(minutes: u32) -> Vec<u16> {
    let at = clock::from_file_time(now() + u64::from(minutes) * MINUTE);
    at.map(|t| t.time_short()).unwrap_or_default()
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
            keyed: None,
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
            said_style: r.text_style(FONT, 11.5, N, Align::Leading)?,
            kit: crow_ui::kit::Styles::new(r)?,
            fields: RefCell::default(),
            focus: None,
            chosen: HashMap::new(),
            said: HashMap::new(),
            failed: None,
        })
    }

    /// Apps whose icons are here already.
    pub fn known_icons(&self) -> HashSet<String> {
        self.icons.keys().cloned().collect()
    }

    /// Takes a worker's result, for a card `w` wide. Returns whether the list changed.
    pub fn take(&mut self, f: Found, r: &Renderer, w: f32) -> bool {
        let told = f.done.is_some();
        match f.done {
            Some((id, Ok(()))) => {
                self.said.remove(&id);
            }
            Some((id, Err(e))) => {
                self.said.insert(id, Said::Failed(e));
                self.failed = Some(id);
            }
            None => {}
        }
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
            if told {
                self.relayout(r, w);
            }
            return told;
        }
        self.state = State::Read;
        // What was there before CrowShell started is not news.
        if self.seen.is_none() {
            self.seen = Some(notes.first().map_or(0, |n| n.time));
        }
        self.items.retain(|i| i.note.id & OWN != 0);
        let theirs: Vec<Item> = notes.into_iter().map(|n| self.item(n, r, w)).collect();
        self.items.extend(theirs);
        // What was typed, chosen and said of those that went goes with them.
        let ids: HashSet<u32> = self.items.iter().map(|i| i.note.id).collect();
        self.fields.borrow_mut().retain(|k, _| ids.contains(&k.0));
        self.chosen.retain(|k, _| ids.contains(&k.0));
        self.said.retain(|k, _| ids.contains(k));
        self.focus = self.focus.filter(|f| ids.contains(&f.0));
        true
    }

    /// Lays the cards out again, after what they say of a click changed.
    fn relayout(&mut self, r: &Renderer, w: f32) {
        let items = std::mem::take(&mut self.items);
        self.items = items.into_iter().map(|i| self.item(i.note, r, w)).collect();
    }

    /// Says `said` on notification `id`'s card (`None`: nothing).
    pub fn say(&mut self, id: u32, said: Option<Said>, r: &Renderer, w: f32) {
        match said {
            Some(s) => self.said.insert(id, s),
            None => self.said.remove(&id),
        };
        self.relayout(r, w);
    }

    /// Cards whose app has not answered within [`TELL_LIMIT`] say that it didn't, and their
    /// buttons work again. Whether one did.
    pub fn unanswered(&mut self, now: Instant, r: &Renderer, w: f32) -> bool {
        let late: Vec<u32> = (self.said.iter())
            .filter(|(_, s)| matches!(s, Said::Busy(t) if now.saturating_duration_since(*t) >= TELL_LIMIT))
            .map(|(id, _)| *id)
            .collect();
        for id in &late {
            self.said
                .insert(*id, Said::Failed("it did not answer".into()));
            self.failed = Some(*id);
        }
        if !late.is_empty() {
            self.relayout(r, w);
        }
        !late.is_empty()
    }

    /// How long until the next card that is telling its app runs out of time.
    pub fn tell_due(&self, now: Instant) -> Option<Duration> {
        (self.said.values())
            .filter_map(|s| match s {
                Said::Busy(t) => Some(TELL_LIMIT.saturating_sub(now.saturating_duration_since(*t))),
                _ => None,
            })
            .min()
    }

    /// A notification whose app could not be told, since this was last asked.
    pub fn failed_lately(&mut self) -> Option<u32> {
        self.failed.take()
    }

    fn item(&self, note: Note, r: &Renderer, w: f32) -> Item {
        let toast = note.toast.as_ref();
        let picture = toast.is_some_and(|t| t.picture.is_some());
        let room = if picture { PICTURE + 10.0 } else { 0.0 };
        let text_w = w - 2.0 * (SIDE + INSET) - room;
        let buttons: Vec<Vec<u16>> = toast
            .map(|t| t.buttons.iter().map(|b| utf16(&b.text)).collect())
            .unwrap_or_default();
        // A text box has the button that sends it beside it, as in Windows.
        let (inputs, all) = toast.map_or((&[][..], &[][..]), |t| (&t.inputs[..], &t.buttons[..]));
        let beside: Vec<Option<usize>> = inputs
            .iter()
            .map(|i| match i.kind {
                Kind::Text { .. } => all.iter().position(|b| b.input.as_ref() == Some(&i.id)),
                Kind::Choice(_) => None,
            })
            .collect();
        let row = (0..all.len()).filter(|b| !beside.contains(&Some(*b)));
        let row: Vec<usize> = row.collect();
        let mut fields = self.fields.borrow_mut();
        for (k, i) in inputs.iter().enumerate() {
            if matches!(i.kind, Kind::Text { .. }) {
                let f = || Field::with(&i.default);
                fields.entry((note.id, k)).or_insert_with(f);
            }
        }
        drop(fields);
        let app_name = if note.app.is_empty() {
            "Windows"
        } else {
            &note.app
        };
        let said = self.said.get(&note.id).map(|s| match s {
            Said::Busy(_) => (utf16(&format!("Telling {app_name}\u{2026}")), MUTED),
            Said::Failed(e) => {
                let e = e.trim().trim_end_matches('.');
                (utf16(&format!("{app_name} could not be told: {e}")), RED)
            }
            Said::Later(at) => {
                let mut t = utf16("Comes back at ");
                t.extend(at);
                (t, MUTED)
            }
        });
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
        let mut item = Item {
            title: utf16(&note.title),
            app: utf16(app_name),
            h: 0.0,
            body,
            body_h,
            buttons,
            beside,
            row,
            said,
            note,
        };
        let text = (title_h + body_h).max(if picture { PICTURE } else { 0.0 });
        item.h = 10.0 + ICON + 6.0 + text + item.parts_h() + 10.0;
        item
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

    /// What a click on notification `id`, or on one of its buttons, does, with what is in its
    /// boxes and choices; `None`: its app does not say.
    pub fn act(&self, id: u32, button: Option<usize>) -> Option<Act> {
        let n = &self.get(id)?.note;
        let t = n.toast.as_ref()?;
        let what = match button {
            Some(b) => t.buttons.get(b)?.does.clone(),
            None => t.click.clone()?,
        };
        let inputs = t.inputs.iter().enumerate();
        let inputs = inputs.map(|(k, i)| (i.id.clone(), self.value(id, k, i)));
        Some(Act {
            id,
            app_id: n.app_id.clone(),
            what,
            inputs: inputs.collect(),
            opens: button.is_none(),
        })
    }

    /// What is in input `k` of notification `id`: the text, or the id of the choice.
    fn value(&self, id: u32, k: usize, i: &Input) -> String {
        match &i.kind {
            Kind::Text { .. } => self.fields.borrow().get(&(id, k)).map(|f| f.text.clone()),
            Kind::Choice(all) => self
                .chosen
                .get(&(id, k))
                .and_then(|c| all.get(*c))
                .map(|c| c.0.clone()),
        }
        .unwrap_or_else(|| i.default.clone())
    }

    /// The minutes a snooze lasts, as chosen.
    pub fn snooze_minutes(act: &Act) -> u32 {
        let Does::Snooze(Some(input)) = &act.what else {
            return toast::SNOOZE_MINUTES;
        };
        let chosen = act.inputs.iter().find(|(id, _)| id == input);
        toast::snooze_minutes(chosen.map(|c| c.1.as_str()))
    }

    /// The app of notification `id` is being told of a click.
    pub fn is_busy(&self, id: u32) -> bool {
        matches!(self.said.get(&id), Some(Said::Busy(_)))
    }

    /// A box is typed in.
    pub fn typing(&self) -> bool {
        self.focus.is_some()
    }

    /// Nothing is typed in any more (what was typed stays).
    pub fn blur(&mut self) -> bool {
        self.focus.take().is_some()
    }

    /// The mouse went down on an input (`hit`), at `at` of the window: a box is typed in from
    /// there, a choice goes to the next. Returns whether a box is typed in now.
    pub fn press(&mut self, hit: Hit, at: (f32, f32), r: &Renderer, win: Option<Win>) -> bool {
        let Hit::Input(id, k) = hit else {
            return false;
        };
        let Some(i) = self.get(id).and_then(|i| i.inputs().get(k)) else {
            return false;
        };
        if let Kind::Choice(all) = &i.kind {
            let now = self.chosen.get(&(id, k)).copied();
            let now = now.or_else(|| all.iter().position(|c| c.0 == i.default));
            let next = now.map_or(0, |n| (n + 1) % all.len());
            self.chosen.insert((id, k), next);
            return false;
        }
        let cx = Cx {
            win,
            r,
            st: &self.kit,
            at,
            size: (0.0, 0.0),
        };
        let shift = crow_win32::msg::key_down(crow_win32::msg::VK_SHIFT);
        if let Some(f) = self.fields.borrow_mut().get_mut(&(id, k)) {
            f.click(&cx, shift && self.focus == Some((id, k)));
        }
        self.focus = Some((id, k));
        true
    }

    /// A character typed into the box typed in. Returns whether something changed.
    pub fn char(&mut self, c: char, win: Option<Win>) -> bool {
        let Some(at) = self.focus else { return false };
        let mut fields = self.fields.borrow_mut();
        let Some(f) = fields.get_mut(&at) else {
            return false;
        };
        // Enter, Tab and Escape are keys of their own.
        if matches!(c, '\r' | '\n' | '\t' | '\u{1b}') {
            return false;
        }
        f.char(c, win) != Typed::No
    }

    /// A key pressed in the box typed in.
    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool) -> Typed {
        let Some(at) = self.focus else {
            return Typed::No;
        };
        let mut fields = self.fields.borrow_mut();
        fields
            .get_mut(&at)
            .map_or(Typed::No, |f| f.key(vk, ctrl, shift))
    }

    /// What Enter in the box typed in presses: the button beside it, else the first of the
    /// row that tells the app; nothing while the box is empty.
    pub fn enter(&self) -> Option<Hit> {
        let (id, k) = self.focus?;
        let i = self.get(id)?;
        let empty = self
            .fields
            .borrow()
            .get(&(id, k))
            .is_none_or(|f| f.text.trim().is_empty());
        if empty {
            return None;
        }
        let buttons = &i.note.toast.as_ref()?.buttons;
        let calls = |b: &usize| matches!(buttons[*b].does, Does::App(_));
        let b =
            (i.beside.get(k).copied().flatten()).or_else(|| i.row.iter().copied().find(calls))?;
        Some(Hit::Button(id, b))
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

    /// What is at a point of a card: one of its buttons or inputs, or itself.
    fn hit_card(i: &Item, card: Rect, x: f32, y: f32) -> Hit {
        let id = i.note.id;
        let parts = i.parts(card);
        for (k, (r, beside)) in parts.inputs.iter().enumerate() {
            if r.contains(x, y) {
                return Hit::Input(id, k);
            }
            if let Some((b, r)) = beside
                && r.contains(x, y)
            {
                return Hit::Button(id, *b);
            }
        }
        match parts.row.iter().find(|(_, r)| r.contains(x, y)) {
            Some((b, _)) => Hit::Button(id, *b),
            None => Hit::Open(id),
        }
    }

    pub fn draw_one(&self, c: &mut Canvas<'_>, r: &Renderer, id: u32, card: Rect) {
        if let Some(i) = self.get(id) {
            self.draw_card(c, r, i, card, now());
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

    pub fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, p: Rect) {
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
        let (now, renderer) = (now(), r);
        c.clip(Self::list_area(p), |c| {
            for (row, r) in self.placed(p) {
                match row {
                    Row::Head(i, n) => self.draw_head(c, i, n, r),
                    Row::Card(i) => self.draw_card(c, renderer, i, r, now),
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

    /// Whether notification `id`'s card is under the mouse, or Tab is in it: then it shows its
    /// ✕ where its time is, which is otherwise there to be clicked but not seen.
    fn is_over(&self, id: u32) -> bool {
        let of = |h: Option<Hit>| matches!(h, Some(Hit::Open(h) | Hit::Dismiss(h) | Hit::Button(h, _) | Hit::Input(h, _)) if h == id);
        of(self.hover) || of(self.keyed)
    }

    fn draw_card(&self, c: &mut Canvas<'_>, renderer: &Renderer, i: &Item, r: Rect, now: u64) {
        let id = i.note.id;
        let over = self.is_over(id);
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
        let parts = i.parts(r);
        let busy = self.is_busy(id);
        let button = |c: &mut Canvas<'_>, k: usize, b: Rect| {
            let hover = self.hover == Some(Hit::Button(id, k)) && !busy;
            c.fill_round_rect(b, 8.0, if hover { CARD_PRESSED } else { CARD_HOVER });
            let color = if busy { FAINT } else { TEXT };
            c.text(&i.buttons[k], &self.link, b.inset(6.0, 0.0), color);
        };
        if let (Some(at), Some((text, color))) = (parts.said, &i.said) {
            c.text(text, &self.said_style, at, *color);
        }
        for (k, (b, beside)) in parts.inputs.iter().enumerate() {
            self.draw_input(c, renderer, i, k, *b);
            if let Some((n, at)) = beside {
                button(c, *n, *at);
            }
        }
        for (k, b) in &parts.row {
            button(c, *k, *b);
        }
    }

    /// A box to answer in, or a choice.
    fn draw_input(&self, c: &mut Canvas<'_>, r: &Renderer, i: &Item, k: usize, at: Rect) {
        let id = i.note.id;
        let Some(input) = i.inputs().get(k) else {
            return;
        };
        // A little darker than the card, so that it reads as a place to type.
        c.fill_round_rect(at, 8.0, Color::rgba(0, 0, 0, 0.22));
        let mut hits = Vec::new();
        let mut ui = Ui::new(c, r, &self.kit, self.hover, &mut hits);
        match &input.kind {
            Kind::Text { hint } => {
                let mut fields = self.fields.borrow_mut();
                if let Some(f) = fields.get_mut(&(id, k)) {
                    let focused = self.focus == Some((id, k));
                    f.draw(&mut ui, at, Hit::Input(id, k), focused, None, hint);
                }
            }
            Kind::Choice(all) => {
                let hover = self.hover == Some(Hit::Input(id, k));
                ui.c.fill_round_rect(at, 8.0, if hover { CARD_HOVER } else { CARD });
                let now = self.chosen.get(&(id, k)).and_then(|n| all.get(*n));
                let now = now.or_else(|| all.iter().find(|c| c.0 == input.default));
                let text = match (input.title.trim(), now) {
                    ("", Some(c)) => c.1.clone(),
                    (t, Some(c)) => format!("{t}  {}", c.1),
                    (t, None) => t.to_string(),
                };
                let t = Rect::new(at.x + 10.0, at.y, at.w - 40.0, at.h);
                ui.text(&text, &self.kit.body, t, TEXT);
                let g = Rect::new(at.right() - 28.0, at.y, 20.0, at.h);
                ui.glyph('\u{E70D}', &self.kit.glyph_small, g, MUTED); // a chevron
            }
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
                        does: Does::App(text.into()),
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
        let mut chat = note(5, "Teams", "Anna Berg", "Can you send me the slides?", 0);
        let button = |text: &str, does: Does, input: Option<&str>| toast::Button {
            text: text.into(),
            does,
            input: input.map(String::from),
        };
        chat.app_id = "demo chat".into();
        chat.toast = Some(toast::Toast {
            click: Some(Does::App("open".into())),
            buttons: vec![
                button("Send", Does::App("reply".into()), Some("reply")),
                button("Like", Does::App("like".into()), None),
            ],
            inputs: vec![Input {
                id: "reply".into(),
                title: String::new(),
                kind: Kind::Text {
                    hint: "Type a reply".into(),
                },
                default: String::new(),
            }],
            ..Default::default()
        });
        let mut reminder = note(6, "Outlook", "Weekly sync", "10:30 - 11:00, Room 4.12", 1);
        reminder.app_id = "demo reminder".into();
        let choices = [("5", "5 minutes"), ("15", "15 minutes"), ("60", "1 hour")];
        reminder.toast = Some(toast::Toast {
            buttons: vec![
                button("Snooze", Does::Snooze(Some("when".into())), Some("when")),
                button("Dismiss", Does::Goes, None),
            ],
            inputs: vec![Input {
                id: "when".into(),
                title: "Remind me in".into(),
                kind: Kind::Choice(choices.map(|(a, b)| (a.into(), b.into())).to_vec()),
                default: "15".into(),
            }],
            ..Default::default()
        });
        let notes = vec![
            chat,
            reminder,
            note(3, "Mail", "Crow Weekly", "Three new nests near the mill", 0),
            note(2, "Calendar", "Dentist", long, 12),
            note(4, "Mail", "Anna", "See you at noon?", 30),
            note(1, "Store", "Updates installed", "", 5000),
        ];
        let icons = pictures(notes.iter(), &HashSet::new());
        let found = Found {
            notes: Ok(Some(notes)),
            icons,
            done: None,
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
            done: None,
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
    fn the_hidden_dismiss_shows_where_tab_is() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.take(found(&[30, 20]), &r, 330.0);
        // It is there to be clicked, and to be reached by Tab, but not seen.
        assert!(!n.is_over(30));
        // Tab at the card, or at its ✕: seen; the other card's stays hidden.
        n.keyed = Some(Hit::Open(30));
        assert!(n.is_over(30) && !n.is_over(20));
        n.keyed = Some(Hit::Dismiss(30));
        assert!(n.is_over(30));
        n.keyed = None;
        n.hover = Some(Hit::Button(20, 0));
        assert!(n.is_over(20) && !n.is_over(30));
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
        assert_eq!(
            n.act(3, Some(1)).map(|d| d.what),
            Some(Does::App("Archive".into()))
        );
        assert!(n.act(3, None).is_none() && n.act(2, None).is_none());
    }

    #[test]
    fn what_is_typed_goes_to_the_app() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.demo(&r, 330.0);
        let card = Rect::new(0.0, 0.0, 310.0, n.card_height(5).unwrap());
        // The box above the row, and Send beside it.
        let (boxed, row) = (
            card.bottom() - 10.0 - BUTTON_H - 8.0 - 15.0,
            card.bottom() - 15.0,
        );
        assert_eq!(n.hit_one(5, card, 40.0, boxed), Some(Hit::Input(5, 0)));
        assert_eq!(n.hit_one(5, card, 270.0, boxed), Some(Hit::Button(5, 0)));
        assert_eq!(n.hit_one(5, card, 40.0, row), Some(Hit::Button(5, 1)));
        assert_eq!(n.enter(), None);
        assert!(n.press(Hit::Input(5, 0), (40.0, boxed), &r, None));
        assert_eq!(n.enter(), None); // nothing typed yet
        for c in "On my way 🐦".chars() {
            assert!(n.char(c, None));
        }
        assert!(!n.char('\r', None));
        assert_eq!(n.enter(), Some(Hit::Button(5, 0)));
        let act = n.act(5, Some(0)).unwrap();
        assert_eq!(act.what, Does::App("reply".into()));
        assert_eq!(
            act.inputs,
            [("reply".to_string(), "On my way 🐦".to_string())]
        );
        assert!(!act.opens && n.act(5, None).unwrap().opens);
        // It failed: the card says so, and grows by that line; what was typed stays.
        let h = n.card_height(5).unwrap();
        let found = Found {
            notes: Ok(Some(n.items.iter().map(|i| i.note.clone()).collect())),
            icons: Vec::new(),
            done: Some((5, Err("Class not registered".into()))),
        };
        assert!(n.take(found, &r, 330.0));
        assert_eq!(n.failed_lately(), Some(5));
        assert_eq!(n.failed_lately(), None);
        assert_eq!(n.card_height(5), Some(h + 4.0 + SAID_H));
        assert_eq!(n.act(5, Some(0)).unwrap().inputs[0].1, "On my way 🐦");
        n.blur();
        assert!(!n.typing() && !n.char('x', None));
    }

    #[test]
    fn an_app_that_does_not_answer_is_given_up_on() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.demo(&r, 330.0);
        let h = n.card_height(5).unwrap();
        let t = Instant::now();
        n.say(5, Some(Said::Busy(t)), &r, 330.0);
        assert!(n.is_busy(5));
        assert_eq!(n.tell_due(t), Some(TELL_LIMIT));
        let soon = t + Duration::from_secs(1);
        assert!(!n.unanswered(soon, &r, 330.0) && n.is_busy(5));
        assert_eq!(n.tell_due(soon), Some(TELL_LIMIT - Duration::from_secs(1)));
        // Its activator hangs: the card says so, its buttons work again.
        assert!(n.unanswered(t + TELL_LIMIT, &r, 330.0));
        assert!(!n.is_busy(5) && n.tell_due(t + TELL_LIMIT).is_none());
        assert_eq!(n.failed_lately(), Some(5));
        assert!(matches!(&n.said[&5], Said::Failed(e) if e.contains("did not answer")));
        assert_eq!(n.card_height(5), Some(h + 4.0 + SAID_H));
        assert!(!n.unanswered(t + 2 * TELL_LIMIT, &r, 330.0));
        // It answers after all, and well: the card says nothing more.
        let found = Found {
            notes: Ok(Some(n.items.iter().map(|i| i.note.clone()).collect())),
            icons: Vec::new(),
            done: Some((5, Ok(()))),
        };
        n.take(found, &r, 330.0);
        assert!(!n.said.contains_key(&5));
    }

    #[test]
    fn a_choice_goes_round_and_snoozes() {
        let r = Renderer::new().unwrap();
        let mut n = Notes::new(&r).unwrap();
        n.demo(&r, 330.0);
        let act = n.act(6, Some(0)).unwrap();
        assert_eq!(Notes::snooze_minutes(&act), 15); // the app's default
        assert!(!n.press(Hit::Input(6, 0), (0.0, 0.0), &r, None));
        assert_eq!(Notes::snooze_minutes(&n.act(6, Some(0)).unwrap()), 60);
        n.press(Hit::Input(6, 0), (0.0, 0.0), &r, None);
        assert_eq!(Notes::snooze_minutes(&n.act(6, Some(0)).unwrap()), 5);
        assert!(!n.typing());
        let goes = n.act(6, Some(1)).unwrap();
        assert_eq!(Notes::snooze_minutes(&goes), toast::SNOOZE_MINUTES);
        // Said on the card, and gone with it.
        n.say(6, Some(Said::Later(utf16("10:45"))), &r, 330.0);
        assert!(n.get(6).unwrap().said.is_some());
        assert!(n.take(found(&[20]), &r, 330.0));
        assert!(n.said.is_empty() && n.chosen.is_empty() && n.fields.borrow().is_empty());
    }

    #[test]
    fn says_when_in_short() {
        let n = now();
        assert_eq!(when(n, n), utf16("now"));
        assert_eq!(when(n - 5 * MINUTE, n), utf16("5 min"));
        assert!(!when(n - 3 * 24 * 60 * MINUTE, n).is_empty());
    }
}
